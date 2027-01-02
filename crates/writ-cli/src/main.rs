//! writ CLI — the human (and agent) interface to writ.

mod finish;
mod init;
mod watch_ui;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process;

use clap::{Parser, Subcommand};
use colored::Colorize;
use writ_core::agent::{AgentUpdate, TrustLevel};
use writ_core::config::{self, GlobalConfig, ProjectConfig};
use writ_core::context::{ContextFilter, ContextLimits, ContextScope};
use writ_core::diff::LineOp;
use writ_core::format;
use writ_core::seal::{AgentIdentity, AgentType, ChangeType, TaskStatus, Verification};
use writ_core::seal_scope::{self, ScopeMode, SealScope};
use writ_core::spec::{Spec, SpecUpdate};
use writ_core::{Repository, WritError};

#[derive(Parser)]
#[command(name = "writ", about = "writ — AI-native version control", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize writ in this project: detect git, import baseline, install hooks.
    Init {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,

        /// Deployment profile for GC configuration.
        /// Values: raspberry-pi, development (default), production, enterprise.
        #[arg(long, default_value = "development")]
        profile: String,

        /// Create a spec during init (convenience shortcut).
        /// Example: --spec auth --title "Authentication" --description "JWT auth system"
        #[arg(long)]
        spec: Option<String>,

        /// Title for the spec created with --spec. Defaults to the spec ID.
        #[arg(long, requires = "spec")]
        title: Option<String>,

        /// Description for the spec created with --spec.
        #[arg(long, requires = "spec")]
        description: Option<String>,

        /// Accept all defaults without prompting (CI-safe).
        #[arg(long, short = 'y')]
        yes: bool,

        /// Create only .writ/ directory, no framework integration files.
        #[arg(long)]
        bare: bool,

        /// Skip git integration even if git repo detected.
        #[arg(long)]
        no_git: bool,

        /// Skip Claude Code integration.
        #[arg(long)]
        no_claude: bool,

        /// Skip Codex / OpenAI integration.
        #[arg(long)]
        no_codex: bool,

        /// Skip generic agent instructions.
        #[arg(long)]
        no_generic: bool,

        /// Comma-separated list of frameworks to enable: claude,codex,generic.
        #[arg(long, value_delimiter = ',')]
        frameworks: Option<Vec<String>>,

        /// Set output format for this project: toon, json, json-compact.
        #[arg(long = "output-format")]
        output_fmt: Option<String>,

        /// Set project name (default: auto-detected from manifest or directory name).
        #[arg(long)]
        name: Option<String>,

        /// Re-prompt for project-level settings even if global config exists.
        #[arg(long)]
        reconfigure: bool,
    },

    /// Remove writ from this project (inverse of init).
    Uninit {
        /// Skip confirmation prompt.
        #[arg(long, alias = "yes", short = 'y')]
        force: bool,

        /// Keep the .writignore file.
        #[arg(long)]
        keep_writignore: bool,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Deprecated: use `writ uninit` instead.
    #[command(hide = true)]
    Uninstall {
        /// Skip confirmation prompt.
        #[arg(long)]
        force: bool,

        /// Keep the .writignore file.
        #[arg(long)]
        keep_writignore: bool,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Deprecated: use `writ init` instead.
    #[command(hide = true)]
    Install {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,

        /// Deployment profile for GC configuration.
        #[arg(long, default_value = "development")]
        profile: String,

        /// Create a spec during install.
        #[arg(long)]
        spec: Option<String>,

        /// Title for the spec created with --spec.
        #[arg(long, requires = "spec")]
        title: Option<String>,

        /// Description for the spec created with --spec.
        #[arg(long, requires = "spec")]
        description: Option<String>,
    },

    /// Create and manage tasks (spec + workspace in one command).
    ///
    /// Each task gets its own workspace directory at `workspaces/<id>/` where
    /// an agent can work without interfering with other agents.
    ///
    /// Usage:
    ///   writ task "description"     Create a new task
    ///   writ task list              List all active tasks
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Task {
        /// Task description (used as spec title and prompt suggestion).
        title: Option<String>,

        /// Override the auto-derived spec/workspace ID.
        #[arg(long)]
        id: Option<String>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,

        #[command(subcommand)]
        action: Option<TaskCommands>,
    },

    /// Create specs in batch from a list of task descriptions.
    /// Accepts inline arguments, -f file (one task per line), or stdin.
    Plan {
        /// Task descriptions (inline). Each becomes a spec.
        tasks: Vec<String>,

        /// Read tasks from a file (one per line).
        #[arg(short, long)]
        file: Option<String>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show working directory state.
    State {
        /// Output format: "human" (default), "json", "json-compact", or "brief".
        #[arg(long)]
        format: Option<String>,
    },

    /// Create a seal (structured checkpoint) from current changes.
    Seal {
        /// Summary of what changed and why.
        #[arg(long, short, required_unless_present = "auto")]
        summary: Option<String>,

        /// Let writ write the summary ("auto: seal <paths>"); needs --paths.
        /// The fix an auto seal refusal hands the agent (sprint 6).
        #[arg(long, requires = "paths")]
        auto: bool,

        /// Agent or human identifier. Uses `default_agent` setting if configured,
        /// otherwise defaults to "human" (sets agent_type=human).
        /// Any non-"human" value sets agent_type=agent.
        #[arg(long)]
        agent: Option<String>,

        /// Linked spec ID.
        #[arg(long)]
        spec: Option<String>,

        /// Task status: in-progress, complete, or blocked.
        #[arg(long, default_value = "in-progress")]
        status: String,

        /// Seal only these paths (comma-separated). Remaining changes stay pending.
        #[arg(long, value_delimiter = ',')]
        paths: Option<Vec<String>>,

        /// Number of tests that passed.
        #[arg(long)]
        tests_passed: Option<u32>,

        /// Number of tests that failed.
        #[arg(long)]
        tests_failed: Option<u32>,

        /// Whether the code was linted.
        #[arg(long)]
        linted: bool,

        /// Allow sealing with no file changes (e.g. metadata-only updates).
        #[arg(long)]
        allow_empty: bool,

        /// Expected HEAD seal ID (for optimistic conflict detection).
        #[arg(long)]
        expected_head: Option<String>,

        /// Reject seals that modify files outside the agent's scope constraints.
        #[arg(long)]
        enforce_scope: bool,

        /// Seal even if it removes lines that earlier seals of the same spec
        /// added (refused by default: another agent's version may be on disk).
        #[arg(long)]
        force: bool,

        /// Allow removing this spec's own earlier lines in these files only
        /// (comma-separated); every other file is still checked.
        #[arg(long, value_delimiter = ',', value_name = "PATH")]
        allow_removals: Vec<String>,
    },

    /// Inspect a specific seal.
    Show {
        /// Seal ID (supports short prefix).
        seal_id: String,

        /// Include the diff introduced by this seal.
        #[arg(long)]
        diff: bool,

        /// Output format: "human" (default), "json", "json-compact", or "brief".
        #[arg(long)]
        format: Option<String>,
    },

    /// Show seal history.
    Log {
        /// Output format: "human" (default), "json", "json-compact", or "brief".
        #[arg(long)]
        format: Option<String>,

        /// Maximum number of seals to show.
        #[arg(long, short)]
        limit: Option<usize>,

        /// Show seals for a specific spec (uses spec-scoped head).
        #[arg(long)]
        spec: Option<String>,

        /// Show seals from ALL branches (global + spec heads), not just HEAD.
        /// Useful for seeing work by agents on diverged branches.
        #[arg(long)]
        all: bool,
    },

    /// Show what changed (content-level diff).
    Diff {
        /// First seal ID (for seal-to-seal diff).
        #[arg(long)]
        from: Option<String>,

        /// Second seal ID (for seal-to-seal diff).
        #[arg(long)]
        to: Option<String>,

        /// Output format: "human" (default), "json", "json-compact", or "brief".
        #[arg(long)]
        format: Option<String>,

        /// Filter diff to files changed by a specific spec.
        #[arg(long)]
        spec: Option<String>,

        /// Filter diff to files changed by a specific agent.
        #[arg(long)]
        agent: Option<String>,

        /// Only show changes from completed specs.
        #[arg(long)]
        completed: bool,

        /// Include in-progress specs (used with --completed to show all).
        #[arg(long)]
        all: bool,

        /// Show diff for a single file only.
        #[arg(long)]
        file: Option<String>,

        /// Summary only: file names and line counts, no diff content.
        #[arg(long)]
        stat: bool,

        /// Show only file names that changed (no line counts, no diff content).
        #[arg(long)]
        name_only: bool,

        /// Show changes from completed specs not yet committed to git.
        #[arg(long)]
        cached: bool,
    },

    /// Dump structured context for LLM consumption.
    Context {
        /// Scope to a specific spec ID.
        #[arg(long)]
        spec: Option<String>,

        /// Scope entire context to an agent's world (their specs, files, risks).
        /// Unlike --agent which filters seal history, --for-agent scopes everything.
        #[arg(long)]
        for_agent: Option<String>,

        /// Maximum number of recent seals to include.
        #[arg(long, default_value = "10")]
        seal_limit: usize,

        /// Filter seals by task status (in-progress, complete, blocked).
        #[arg(long)]
        status: Option<String>,

        /// Filter seals by agent ID.
        #[arg(long)]
        agent: Option<String>,

        /// Output format: "json" (default), "json-compact", "human", or "brief".
        /// Note: context defaults to "json" unlike other commands.
        #[arg(long)]
        format: Option<String>,

        /// Max entries per path list (pending changes, working state, file
        /// scope, agent ownership). Default 50. 0 means unlimited.
        #[arg(long)]
        max_files: Option<usize>,

        /// Trim output until it fits this many bytes in the chosen format:
        /// file lists first, then file scope, then recent seals down to 3.
        #[arg(long)]
        budget: Option<usize>,
    },

    /// Human-readable summary of all work done in this writ session.
    /// Designed for the round-trip: writ init -> agents work -> writ summary -> git commit.
    Summary {
        /// Output format: "human" (default from settings), "json", "commit", or "pr".
        /// "commit" outputs a concise one-line commit message.
        /// "pr" outputs a detailed PR description with full spec/agent breakdown.
        #[arg(long)]
        format: Option<String>,
    },

    /// Fleet-aware project status: agent activity, spec progress, commit readiness.
    /// High-level porcelain view — complements `writ state` (low-level plumbing).
    Status {
        /// Show all completed specs in detail.
        #[arg(long)]
        completed: bool,

        /// Show all in-progress specs in detail.
        #[arg(long)]
        active: bool,

        /// Filter by agent name.
        #[arg(long)]
        agent: Option<String>,

        /// Detail view of one spec.
        #[arg(long)]
        spec: Option<String>,

        /// Live-updating view (refresh every 5 seconds by default).
        #[arg(long)]
        watch: bool,

        /// Refresh interval in seconds for --watch mode.
        #[arg(long, default_value = "5")]
        interval: u64,

        /// Output format: "human" (default), "json", "json-compact", "toon".
        #[arg(long)]
        format: Option<String>,
    },

    /// Commit completed spec work to git.
    /// Shows completed specs, generates commit message(s), and creates git commit(s).
    Finish {
        /// Use the full PR-style description as the commit body instead of a one-liner.
        #[arg(long)]
        full: bool,

        /// Dry run: show what would be committed without actually committing.
        #[arg(long)]
        dry_run: bool,

        /// Skip confirmation prompts (for scripts and auto mode).
        #[arg(long, short)]
        yes: bool,

        /// Commit strategy: single (default), per-spec, grouped.
        #[arg(long, default_value = "single")]
        strategy: String,

        /// Also commit changes no completed spec sealed, and edits made
        /// after a file was sealed (working-tree content). Off by default.
        #[arg(long)]
        include_unsealed: bool,

        /// Archive open specs that have no seals and no claim. Without this
        /// flag finish only lists them; it never changes a spec's lifecycle.
        #[arg(long)]
        archive_unclaimed: bool,

        /// Refuse to commit when a completed spec's own sealed version of a
        /// file is stale (a later seal by a spec outside this finish recorded
        /// different content); lists each path with the later spec and seal.
        #[arg(long)]
        strict: bool,

        /// Skip the check of the staged tree before each commit
        /// (`[workflow] finish_check`, default `cargo check` for Cargo
        /// projects).
        #[arg(long)]
        no_check: bool,

        /// Finish even when `writ doctor` reports red findings. The refusal
        /// is skipped, not hidden: the findings are still printed.
        #[arg(long)]
        force: bool,

        /// Accept the removals a seal captured from another spec's version
        /// (the survival tier names the seal). Repeatable; never blocks.
        #[arg(long = "accept-removals", value_name = "SEAL")]
        accept_removals: Vec<String>,

        /// Also write the full receipt (what each commit's body
        /// summarizes, as markdown for a PR description) to this file.
        #[arg(long, value_name = "PATH")]
        receipt: Option<PathBuf>,

        /// Create a proposal instead of committing directly (propose mode).
        #[arg(long)]
        propose: bool,

        /// List pending proposals.
        #[arg(long)]
        proposals: bool,

        /// Accept a pending proposal by ID (e.g. prop-20260306-143000).
        #[arg(long)]
        accept: Option<String>,

        /// Reject a pending proposal by ID.
        #[arg(long)]
        reject: Option<String>,

        /// Auto mode: commit immediately without prompts, using project auto config.
        #[arg(long)]
        auto: bool,

        /// Auto-clean workspaces after committing (skip cleanup prompt).
        #[arg(long, conflicts_with = "no_cleanup")]
        cleanup: bool,

        /// Skip workspace cleanup entirely after committing.
        #[arg(long, conflicts_with = "cleanup")]
        no_cleanup: bool,

        /// Write no git note under refs/notes/writ for the commits this
        /// finish makes (`[notes] write = false` turns notes off for good).
        #[arg(long)]
        no_notes: bool,
    },

    /// Restore working directory to a specific seal's state.
    Restore {
        /// Seal ID to restore to (supports short prefix).
        seal_id: String,

        /// Skip confirmation prompt.
        #[arg(long)]
        force: bool,

        /// Restore only these files from the seal (comma separated or
        /// several values); the index, HEAD and every other file are left
        /// as they are. Prompts only when stdin is a terminal.
        #[arg(long, num_args = 1.., value_delimiter = ',')]
        paths: Option<Vec<String>>,

        /// Output format: "human" (default from settings) or "json".
        #[arg(long)]
        format: Option<String>,
    },

    /// Analyze convergence between two specs (three-way merge).
    Converge {
        /// Left spec ID.
        left_spec: String,

        /// Right spec ID.
        right_spec: String,

        /// Output format: "json" (default), "json-compact", "human", or "brief".
        /// Note: converge defaults to "json" unlike other commands.
        #[arg(long)]
        format: Option<String>,

        /// Apply the convergence result to the working directory (clean merges only).
        #[arg(long)]
        apply: bool,
    },

    /// Converge ALL diverged branches in sequence (newest-first ordering).
    /// This is the recommended way to merge after multi-agent parallel work.
    ConvergeAll {
        /// Output format: "json" (default), "json-compact", or "human".
        /// Note: converge-all defaults to "json" unlike other commands.
        #[arg(long)]
        format: Option<String>,

        /// Automatically apply clean merges and resolve conflicts per strategy.
        #[arg(long)]
        apply: bool,

        /// Dry run: show what would be merged without applying.
        #[arg(long)]
        dry_run: bool,

        /// Fallback strategy for irreconcilable conflicts. Uses `convergence.strategy`
        /// setting if configured, otherwise defaults to "escalate".
        /// Deterministic patterns always run regardless of strategy.
        #[arg(long)]
        strategy: Option<String>,

        /// Auto-apply highest-confidence resolutions for escalated conflicts.
        /// Uses `convergence.auto_resolve_min_confidence` setting as threshold
        /// (default 0.85). All decisions are logged to security events for audit.
        #[arg(long)]
        auto_resolve: bool,
    },

    /// Converge work from parallel workspaces back into the main workspace.
    ConvergeWorkspaces {
        /// Workspace names to merge into main.
        workspaces: Vec<String>,

        /// Output format: "json" (default) or "human".
        #[arg(long)]
        format: Option<String>,

        /// Merge strategy for irreconcilable conflicts: "three-way-merge" (default),
        /// "most-recent", or "escalate".
        #[arg(long, default_value = "three-way-merge")]
        strategy: String,

        /// Dry run: show what would be merged without applying.
        #[arg(long)]
        dry_run: bool,
    },

    /// Manage specs (requirements).
    Spec {
        #[command(subcommand)]
        action: SpecCommands,
    },

    /// Bridge between git and writ.
    Bridge {
        #[command(subcommand)]
        action: BridgeCommands,
    },

    /// Push local state to a remote.
    Push {
        /// Remote name (default: origin).
        #[arg(long, default_value = "origin")]
        remote: String,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Pull remote state into local.
    Pull {
        /// Remote name (default: origin).
        #[arg(long, default_value = "origin")]
        remote: String,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Manage remotes.
    Remote {
        #[command(subcommand)]
        action: RemoteCommands,
    },

    /// Verify seal chain integrity and signatures.
    Verify {
        /// Verify the full hash chain from genesis to HEAD.
        #[arg(long)]
        chain: bool,

        /// Verify HEAD chain plus all spec branch chains.
        #[arg(long)]
        all_chains: bool,

        /// Verify a specific seal by ID (or prefix).
        #[arg(long)]
        seal: Option<String>,

        /// Output format: "human" (default from settings) or "json".
        #[arg(long)]
        format: Option<String>,
    },

    /// Regenerate referenced-but-missing store objects from the working tree
    /// or git history, verified by SHA-256. Exits 1 if anything stays missing.
    Repair {
        /// List what is missing and what is recoverable without writing.
        #[arg(long)]
        dry_run: bool,

        /// Output format: "human" (default from settings) or "json".
        #[arg(long)]
        format: Option<String>,
    },

    /// Manage agent identities.
    Agent {
        #[command(subcommand)]
        action: AgentCommands,
    },

    /// View security events and monitoring data.
    Security {
        #[command(subcommand)]
        action: SecurityCommands,
    },

    /// Garbage collection — lifecycle management and storage cleanup.
    Gc {
        #[command(subcommand)]
        action: GcCommands,
    },

    /// Show agent productivity analytics derived from the seal chain.
    Analytics {
        /// Show details for a single agent only.
        #[arg(long)]
        agent: Option<String>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Resolve escalated convergence conflicts.
    /// Run without arguments to see pending escalations.
    Resolve {
        /// File path to resolve. Omit to list pending escalations.
        file: Option<String>,

        /// Quick resolution strategy: left, right, both, or best.
        /// "left" keeps the base version. "right" keeps the incoming version.
        /// "both" concatenates both versions. "best" uses the highest-confidence suggestion.
        #[arg(long)]
        accept: Option<String>,

        /// Resolve all pending escalations at once (requires --accept).
        #[arg(long)]
        all: bool,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Persistent repository settings.
    Config {
        #[command(subcommand)]
        action: ConfigCommands,
    },

    /// Start the MCP (Model Context Protocol) server for native AI agent integration.
    #[command(name = "mcp-serve")]
    McpServe,

    /// Run by the generated Claude Code SessionEnd hook: record that the
    /// host ended this session (a second proof for `spec release --stale`).
    #[command(name = "session-end", hide = true)]
    SessionEnd,

    /// Run by the generated Claude Code hooks (sprint 6 auto seal): reads the
    /// hook event as JSON on stdin; always exits 0 (errors go to
    /// .writ/hooks.log).
    #[command(name = "hook", hide = true)]
    Hook,

    /// What happened since a point, for the next person or agent: agents,
    /// specs, shared files and how each merge resolved, unsealed work, the
    /// doctor result and the one next action. Read only.
    Handoff {
        /// Start of the window: a seal id, a time (RFC 3339 or YYYY-MM-DD),
        /// or `last-finish` (the default).
        #[arg(long)]
        since: Option<String>,

        /// Output format: "markdown" (default), "brief", "json", "pr" (the
        /// full receipt for a PR description) or "receipt" (the commit body
        /// form). "pr" and "receipt" describe what a finish would commit
        /// now, or with --commit what a finish committed.
        #[arg(long, default_value = "markdown")]
        format: String,

        /// Also run doctor's survival tier (slower; fast tier by default).
        #[arg(long)]
        survival: bool,

        /// The receipt of this finish commit (any git revision), rebuilt
        /// from its records. Implies --format pr unless "receipt" or "json".
        #[arg(long, value_name = "REV")]
        commit: Option<String>,
    },

    /// Why a file is the way it is: the specs that sealed it in order, what
    /// each added and removed, any override, and the merge that produced
    /// the current content. Read only.
    Why {
        /// Repository-relative path.
        path: String,

        /// Output format: "markdown" (default) or "json".
        #[arg(long, default_value = "markdown")]
        format: String,
    },

    /// Write .mcp.json config so Claude Code discovers writ's MCP tools.
    #[command(name = "mcp-install")]
    McpInstall {
        /// Write to Claude Desktop config instead of project .mcp.json.
        #[arg(long)]
        desktop: bool,
    },

    /// Manage isolated parallel workspaces.
    Workspace {
        #[command(subcommand)]
        action: WorkspaceCommands,
    },

    /// Monitor for new seals and auto-converge overlapping changes in real-time.
    ///
    /// Runs as a foreground terminal process by default, showing live seal activity
    /// and convergence events. Use --daemon for background mode.
    Watch {
        /// Polling interval in seconds (default: 5, or from config).
        #[arg(long)]
        interval: Option<u64>,

        /// Disable auto-convergence (watch and report only, don't merge).
        #[arg(long)]
        no_auto_converge: bool,

        /// Run as a background daemon process.
        #[arg(long)]
        daemon: bool,

        /// Stop a running daemon.
        #[arg(long)]
        stop: bool,

        /// Show daemon status and recent activity.
        #[arg(long, name = "watch_status")]
        status: bool,
    },

    /// Name every bad state in this repository and the command that fixes
    /// it. Runs the fast tier; exits 0 when clean, 1 on any finding.
    Doctor {
        /// Output format: "human" (default) or "json".
        #[arg(long)]
        format: Option<String>,

        /// Same as `--format json` (kept for scripts written against 0.3).
        #[arg(long, hide = true)]
        json: bool,

        /// Accept the permanent loss of these objects (hash prefixes, 12+
        /// hex chars): add them to `[doctor] allow_missing`, then run doctor.
        #[arg(long, num_args = 1.., value_name = "PREFIX")]
        allow_missing: Vec<String>,

        /// Attempt to fix problems (reserved for future use).
        #[arg(long)]
        fix: bool,

        /// Also run the survival tier: every line the specs sealed is still
        /// there or a later seal replaced it (cached until the store changes).
        #[arg(long)]
        survival: bool,
    },
}

#[derive(Subcommand)]
enum TaskCommands {
    /// List all active tasks and their status.
    List {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },
}

#[derive(Subcommand)]
enum AgentCommands {
    /// Register a new agent identity.
    Register {
        /// Agent identifier (alphanumeric, hyphens, underscores, dots).
        name: String,

        /// Trust level: full, standard, restricted, or untrusted.
        #[arg(long, default_value = "standard")]
        trust_level: String,

        /// Scope constraint glob pattern (repeatable).
        #[arg(long)]
        scope: Option<Vec<String>>,

        /// Who is registering this agent.
        #[arg(long, default_value = "human")]
        registered_by: String,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// List all registered agents.
    List {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show details for a specific agent.
    Show {
        /// Agent identifier.
        name: String,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Revoke an agent (permanent, removes keys).
    Revoke {
        /// Agent identifier.
        name: String,

        /// Reason for revocation.
        #[arg(long)]
        reason: String,

        /// When the compromise started (RFC 3339). If omitted, assumes now.
        /// All seals by this agent after this time are flagged as compromised.
        #[arg(long)]
        compromise_timestamp: Option<String>,
    },

    /// Suspend an agent (temporary).
    Suspend {
        /// Agent identifier.
        name: String,
    },

    /// Reactivate a suspended agent.
    Reactivate {
        /// Agent identifier.
        name: String,
    },

    /// Manage an agent's scope constraints.
    Scope {
        /// Agent identifier.
        name: String,

        /// Add a scope constraint glob pattern.
        #[arg(long)]
        add: Option<String>,

        /// Remove a scope constraint pattern.
        #[arg(long)]
        remove: Option<String>,

        /// List current scope constraints.
        #[arg(long)]
        list: bool,

        /// Replace all scope constraints (comma-separated).
        #[arg(long, value_delimiter = ',')]
        set: Option<Vec<String>>,
    },
}

#[derive(Subcommand)]
enum SpecCommands {
    /// Register a new spec.
    ///
    /// Usage:
    ///   writ spec add "brief task description"         (auto-generates hash ID)
    ///   writ spec add --id my-id --title "My task"     (explicit ID, backward compat)
    Add {
        /// Task summary (positional). Auto-generates a hash ID and uses this as the title.
        #[arg(value_name = "SUMMARY")]
        summary: Option<String>,

        /// Finding 270: the task summary as a flag, the same `-s` that
        /// `writ seal` and `writ spec done` take. Same meaning as the
        /// positional summary (the title); give one or the other.
        #[arg(
            short = 's',
            long = "summary",
            value_name = "SUMMARY",
            conflicts_with = "summary"
        )]
        summary_flag: Option<String>,

        /// Explicit spec identifier (overrides auto-generation).
        #[arg(long)]
        id: Option<String>,

        /// Spec title (overrides summary when used with --id).
        #[arg(long)]
        title: Option<String>,

        /// Spec description.
        #[arg(long, default_value = "")]
        description: String,

        /// Acceptance criteria (repeat for multiple).
        #[arg(long)]
        acceptance_criteria: Option<Vec<String>>,

        /// Design notes (repeat for multiple).
        #[arg(long)]
        design_notes: Option<Vec<String>>,

        /// Tech stack (comma-separated).
        #[arg(long, value_delimiter = ',')]
        tech_stack: Option<Vec<String>>,

        /// Agent identity recorded as the spec's creator (and claimant with
        /// --claim). Resolved like every command: --agent > WRIT_AGENT_ID >
        /// default_agent > framework session > human.
        #[arg(long)]
        agent: Option<String>,

        /// Claim the new spec for the resolved agent. Without it the spec is
        /// created unclaimed.
        #[arg(long)]
        claim: bool,

        /// Files this spec owns: paths, `dir/` prefixes, or globs such as
        /// `src/auth/**`, comma-separated or repeated
        /// (`--scope "app.py,tests/*"`). Sets the spec's file_scope, so
        /// `writ seal` without --paths captures exactly these files.
        #[arg(long = "scope", value_name = "GLOB")]
        scope: Vec<String>,
    },

    /// Show all specs and their status.
    Status {
        /// Filter by lifecycle state: active, stale, completed, cancelled, archived.
        #[arg(long)]
        state: Option<String>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Cancel a spec (transitions lifecycle to Cancelled).
    Cancel {
        /// Spec ID to cancel.
        id: String,
    },

    /// Mark a spec as done — all work is complete.
    /// Creates a final seal and transitions the spec to complete status.
    /// If only one active spec exists, the ID is auto-detected.
    Done {
        /// Spec ID to complete (auto-detected if only one active spec).
        id: Option<String>,

        /// Completion summary describing what was accomplished.
        #[arg(short, long)]
        summary: Option<String>,

        /// Agent ID for the final seal.
        #[arg(long)]
        agent: Option<String>,

        /// Seal only these paths (comma-separated) in the final seal. Without
        /// it, the final seal takes only files the spec owns, never others.
        #[arg(long, value_delimiter = ',', conflicts_with = "no_seal")]
        paths: Option<Vec<String>>,

        /// Close the spec without a final seal; pending files stay pending.
        #[arg(long)]
        no_seal: bool,

        /// Seal even if the final seal removes lines that earlier seals of
        /// this spec added (refused by default).
        #[arg(long, conflicts_with = "no_seal")]
        force: bool,

        /// Allow removing this spec's own earlier lines in these files only
        /// (comma-separated); every other file is still checked.
        #[arg(
            long,
            value_delimiter = ',',
            value_name = "PATH",
            conflicts_with = "no_seal"
        )]
        allow_removals: Vec<String>,
    },

    /// Complete a spec's lifecycle (transitions to Completed).
    /// Requires the spec's user-facing status to already be 'complete'.
    Complete {
        /// Spec ID to complete.
        id: String,
    },

    /// Show details of a single spec.
    Show {
        /// Spec ID to show.
        id: String,

        /// Output format: "human" (default) or "json" (the spec record).
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Update a spec's status or metadata.
    Update {
        /// Spec ID to update.
        id: String,

        /// New status: pending, in-progress, complete, blocked.
        #[arg(long)]
        status: Option<String>,

        /// Replacement dependency list (comma-separated spec IDs).
        #[arg(long, value_delimiter = ',')]
        depends_on: Option<Vec<String>>,

        /// Replacement file scope list (comma-separated paths).
        #[arg(long, value_delimiter = ',')]
        file_scope: Option<Vec<String>>,

        /// Replacement acceptance criteria (repeat for multiple).
        #[arg(long)]
        acceptance_criteria: Option<Vec<String>>,

        /// Replacement design notes (repeat for multiple).
        #[arg(long)]
        design_notes: Option<Vec<String>>,

        /// Replacement tech stack (comma-separated).
        #[arg(long, value_delimiter = ',')]
        tech_stack: Option<Vec<String>>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Reopen a completed spec, returning it to active state.
    /// Seal history is preserved. Any agent can claim the spec.
    Reopen {
        /// Spec ID to reopen.
        id: String,
    },

    /// Claim a spec for an agent. Prevents other agents from working on it.
    /// On first seal with --spec, the spec is auto-claimed.
    Claim {
        /// Spec ID to claim.
        id: String,

        /// Agent ID claiming this spec (auto-detected if omitted).
        #[arg(long)]
        agent: Option<String>,
    },

    /// Release a claim on a spec. Only the holder can release, unless
    /// --stale (holder provably gone) or --force (a human's decision).
    Release {
        /// Spec ID to release.
        id: String,

        /// Agent releasing the claim (resolved like every command if omitted).
        #[arg(long)]
        agent: Option<String>,

        /// Release another agent's claim only if its holder is provably gone
        /// (same host, its pid exited or was reused). Refuses otherwise and
        /// names the missing evidence; never acts as --force.
        #[arg(long, conflicts_with = "force")]
        stale: bool,

        /// Release a claim held by another agent, a human's decision
        /// (recorded as forced on the spec and in the security log).
        #[arg(long)]
        force: bool,
    },

    /// Assign a spec to a workspace. Scopes the spec to that workspace's context.
    Assign {
        /// Spec ID to assign.
        id: String,

        /// Workspace name to assign the spec to.
        #[arg(long)]
        workspace: String,
    },

    /// Unassign a spec from its workspace, making it globally visible.
    Unassign {
        /// Spec ID to unassign.
        id: String,
    },
}

#[derive(Subcommand)]
enum BridgeCommands {
    /// Import git state as a writ baseline seal.
    Import {
        /// Git ref to import (default: HEAD).
        #[arg(long, default_value = "HEAD")]
        git_ref: String,

        /// Agent identifier for the import seal.
        #[arg(long, default_value = "bridge")]
        agent: String,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Export writ seals as git commits.
    Export {
        /// Git branch to create commits on (default: writ/export).
        #[arg(long, default_value = "writ/export")]
        branch: String,

        /// Print a structured PR body summarizing the exported seals.
        #[arg(long)]
        pr_body: bool,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show bridge sync status.
    Status {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },
}

#[derive(Subcommand)]
enum WorkspaceCommands {
    /// Create a new isolated parallel workspace.
    Create {
        /// Workspace name (lowercase, alphanumeric, hyphens).
        name: String,

        /// Directory for the workspace (default: .writ/ws/<name>/).
        #[arg(long)]
        path: Option<PathBuf>,

        /// Assign matching specs (glob or comma-separated IDs).
        #[arg(long)]
        specs: Option<String>,

        /// Create from another workspace's state instead of main.
        #[arg(long)]
        from: Option<String>,
    },

    /// List all workspaces.
    List {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show workspace status and details.
    Status {
        /// Workspace name (default: current workspace).
        name: Option<String>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Delete a workspace. Cannot delete "main".
    Delete {
        /// Name of the workspace to delete.
        name: String,
        /// Keep the parallel working directory files.
        #[arg(long)]
        keep_files: bool,
        /// Skip confirmation prompt.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum RemoteCommands {
    /// Initialize a bare remote directory.
    Init {
        /// Path to create the remote at.
        path: PathBuf,
    },

    /// Add a named remote.
    Add {
        /// Remote name (e.g. "origin").
        name: String,

        /// Filesystem path to the bare remote directory.
        path: String,
    },

    /// Remove a named remote.
    Remove {
        /// Remote name to remove.
        name: String,
    },

    /// List configured remotes.
    List,

    /// Show sync status with a remote.
    Status {
        /// Remote name (default: origin).
        #[arg(long, default_value = "origin")]
        remote: String,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },
}

#[derive(Subcommand)]
enum SecurityCommands {
    /// List recent security events.
    Events {
        /// Filter by severity: info, warning, or critical.
        #[arg(long)]
        severity: Option<String>,

        /// Filter by event type (e.g., convergence_started, scope_violation).
        #[arg(long)]
        event_type: Option<String>,

        /// Maximum number of events to show.
        #[arg(long, short)]
        limit: Option<usize>,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },
}

#[derive(Subcommand)]
enum GcCommands {
    /// Run garbage collection (generate plan and execute).
    Run {
        /// Dry run: show what would be cleaned without executing.
        #[arg(long)]
        dry_run: bool,

        /// Skip confirmation prompt for large cleanups.
        #[arg(long)]
        yes: bool,

        /// Prune objects and seals from committed specs (work already in git).
        #[arg(long)]
        committed: bool,

        /// Proceed even when referenced objects are already missing from the
        /// store. Without it, gc run aborts and lists them.
        #[arg(long)]
        force: bool,

        /// Keep committed objects for N days before pruning (default: 7).
        #[arg(long, default_value = "7")]
        keep_days: u64,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show current storage usage and lifecycle state summary.
    Status {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show detailed storage breakdown by category.
    Storage {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Audit storage: show what's active, committed, and prunable.
    Audit {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Show GC audit history.
    Log {
        /// Maximum number of entries to show.
        #[arg(long, short, default_value = "10")]
        limit: usize,

        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },
}

#[derive(Subcommand)]
enum ConfigCommands {
    /// Set a configuration value.
    Set {
        /// Setting key (e.g., "default_agent", "convergence.auto_resolve").
        key: String,
        /// Setting value.
        value: String,
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Get a configuration value.
    Get {
        /// Setting key.
        key: String,
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// List all configuration settings.
    List {
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },

    /// Remove a configuration value (reset to default).
    Unset {
        /// Setting key.
        key: String,
        /// Output format: "human" (default) or "json".
        #[arg(long, default_value = "human")]
        format: String,
    },
}

fn main() {
    // Reset SIGPIPE to default so piping to `head`, `grep`, etc. doesn't
    // cause a Rust BrokenPipe panic (exit 101) which kills `set -euo pipefail` scripts.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let mut cli = Cli::parse();
    let cwd = std::env::current_dir().unwrap_or_else(|e| {
        eprintln!("error: cannot determine current directory: {e}");
        process::exit(1);
    });
    let cwd = locate_checkout(&mut cli.command, cwd);

    // Finding 227: only a seal says "seal refused" for an unreadable spec
    // record; every other command names the record neutrally.
    let is_seal = matches!(cli.command, Commands::Seal { .. });
    let result = match cli.command {
        Commands::Init {
            format,
            profile,
            spec,
            title,
            description,
            yes,
            bare,
            no_git,
            no_claude,
            no_codex,
            no_generic,
            frameworks,
            output_fmt,
            name,
            reconfigure,
        } => {
            let opts = init::InitOptions {
                yes,
                bare,
                no_git,
                no_claude,
                no_codex,
                no_generic,
                frameworks,
                format: output_fmt,
                name,
                reconfigure,
                output_format: format.clone(),
            };
            cmd_init(&cwd, &format, &profile, spec, title, description, opts)
        }
        Commands::Uninit {
            force,
            keep_writignore,
            format,
        } => cmd_uninit(&cwd, force, keep_writignore, &format),
        Commands::Uninstall {
            force,
            keep_writignore,
            format,
        } => {
            eprintln!(
                "{} `writ uninstall` is deprecated — use `writ uninit` instead",
                "notice:".yellow().bold()
            );
            cmd_uninit(&cwd, force, keep_writignore, &format)
        }
        Commands::Install {
            format,
            profile,
            spec,
            title,
            description,
        } => {
            eprintln!(
                "{} `writ install` is deprecated — use `writ init` instead",
                "notice:".yellow().bold()
            );
            let opts = init::InitOptions {
                yes: true, // deprecated path: non-interactive for backward compat
                output_format: format.clone(),
                ..Default::default()
            };
            cmd_init(&cwd, &format, &profile, spec, title, description, opts)
        }
        Commands::Task {
            title,
            id,
            format,
            action,
        } => match action {
            Some(TaskCommands::List { format }) => cmd_task_list(&cwd, &format),
            None => match title {
                Some(title) => cmd_task_create(&cwd, &title, id, &format),
                None => {
                    eprintln!("error: task description is required");
                    eprintln!("  usage: writ task \"description\"");
                    eprintln!("  or:    writ task list");
                    std::process::exit(1);
                }
            },
        },
        Commands::Plan {
            tasks,
            file,
            format,
        } => cmd_plan(&cwd, tasks, file, &format),
        Commands::State { format } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_state(&cwd, &format)
        }
        Commands::Seal {
            summary,
            auto,
            agent,
            spec,
            status,
            paths,
            tests_passed,
            tests_failed,
            linted,
            allow_empty,
            expected_head,
            enforce_scope,
            force,
            allow_removals,
        } => {
            // Finding 98: an explicit --agent is enforced like a detected agent.
            let mut explicit_agent = agent.is_some();
            let mut agent = resolve_agent(agent.as_deref(), &cwd);
            // Finding 169: an ambiguous path is sealed only by one of the
            // identities that could have written it. Finding 168: a
            // subagent's hand-typed --auto fix resolves to its parent; the
            // one subagent candidate is used instead.
            let mut spec = spec;
            if let (Some(ps), Some(writ_dir)) =
                (paths.as_deref(), writ_core::locate::find_store(&cwd))
            {
                match writ_core::auto_seal::ambiguous_gate(&writ_dir, &agent, ps, auto) {
                    Ok(None) => {}
                    Ok(Some(sub)) => {
                        eprintln!("note: sealing as your subagent '{sub}', the one candidate for these paths");
                        agent = sub;
                        explicit_agent = true;
                    }
                    Err(line) => {
                        eprintln!("{} {line}", "ERROR:".red().bold());
                        process::exit(1);
                    }
                }
            }
            // Finding 168: --auto clears the state in every state it is
            // printed in: no spec, or the auto spec closed.
            if auto && spec.is_none() {
                match Repository::open_from_dir(&cwd)
                    .and_then(|repo| writ_core::auto_seal::spec_for_hand_auto(&repo, &agent))
                {
                    Ok(Some(id)) => spec = Some(id),
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!("{} {e}", "ERROR:".red().bold());
                        process::exit(1);
                    }
                }
            }
            let sealed_paths = paths.clone();
            let summary = match (summary, auto) {
                (Some(s), _) => s,
                (None, _) => format!(
                    "{} seal {}",
                    writ_core::auto_seal::AUTO_PREFIX,
                    paths.as_deref().unwrap_or_default().join(", ")
                ),
            };
            let result = cmd_seal(
                &cwd,
                &summary,
                &agent,
                explicit_agent,
                spec,
                &status,
                paths,
                tests_passed,
                tests_failed,
                linted,
                allow_empty,
                expected_head,
                enforce_scope,
                force,
                allow_removals,
                !auto,
            );
            if result.is_ok() {
                if let (Some(ps), Some(writ_dir)) =
                    (sealed_paths.as_deref(), writ_core::locate::find_store(&cwd))
                {
                    writ_core::auto_seal::clear_ambiguous(&writ_dir, ps);
                }
            }
            // Ruling 149 (4): no advisories under --auto (no doctor notice,
            // no context-token warning); the seal result itself still prints.
            if auto {
                result
            } else {
                with_doctor_notice(&cwd, result)
            }
        }
        Commands::Show {
            seal_id,
            diff,
            format,
        } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_show(&cwd, &seal_id, diff, &format)
        }
        Commands::Log {
            format,
            limit,
            spec,
            all,
        } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_log(&cwd, &format, limit, spec, all)
        }
        Commands::Diff {
            from,
            to,
            format,
            spec,
            agent,
            completed,
            all,
            file,
            stat,
            name_only,
            cached,
        } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_diff(
                &cwd, from, to, &format, spec, agent, completed, all, file, stat, name_only, cached,
            )
        }
        Commands::Context {
            spec,
            for_agent,
            seal_limit,
            status,
            agent,
            format,
            max_files,
            budget,
        } => {
            let format = if format.is_none() && std::io::stdout().is_terminal() {
                // No explicit --format and stdout is a terminal → human-readable
                "human".to_string()
            } else {
                resolve_format(format.as_deref(), &cwd, "json")
            };
            let limits = ContextLimits::from_user(max_files, budget);
            cmd_context(
                &cwd, spec, for_agent, seal_limit, status, agent, &format, &limits,
            )
        }
        Commands::Summary { format } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_summary(&cwd, &format)
        }
        Commands::Status {
            completed,
            active,
            agent,
            spec,
            watch,
            interval,
            format,
        } => {
            let format = status_format(format.as_deref(), &cwd);
            cmd_status(
                &cwd, completed, active, agent, spec, watch, interval, &format,
            )
        }
        Commands::Finish {
            full,
            dry_run,
            yes,
            strategy,
            propose,
            proposals,
            accept,
            reject,
            auto,
            cleanup,
            no_cleanup,
            include_unsealed,
            archive_unclaimed,
            strict,
            no_check,
            force,
            accept_removals,
            receipt,
            no_notes,
        } => {
            // Finding 206: the hook does not ask about writ's own writes.
            let _own = writ_core::own_writes::begin("finish");
            if let Err(e) = accept_captured_removals(&cwd, &accept_removals) {
                eprintln!("{} {e}", "error:".red().bold());
                process::exit(1);
            }
            if proposals {
                cmd_finish_proposals(&cwd)
            } else if let Some(id) = accept {
                cmd_finish_accept(&cwd, &id, &strategy, strict, no_check, force)
            } else if let Some(id) = reject {
                cmd_finish_reject(&cwd, &id)
            } else if propose {
                cmd_finish_propose(&cwd, full, &strategy)
            } else if auto {
                cmd_finish_auto(&cwd, &strategy, strict, no_check, force)
            } else {
                cmd_finish(
                    &cwd,
                    FinishOpts {
                        full,
                        dry_run,
                        yes,
                        cleanup,
                        no_cleanup,
                        include_unsealed,
                        archive_unclaimed,
                        strict,
                        no_check,
                        force,
                        receipt,
                        no_notes,
                    },
                    &strategy,
                )
            }
        }
        Commands::Restore {
            seal_id,
            force,
            paths,
            format,
        } => {
            let _own = writ_core::own_writes::begin("restore");
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_restore(&cwd, &seal_id, force, paths.as_deref(), &format)
        }
        Commands::Converge {
            left_spec,
            right_spec,
            format,
            apply,
        } => {
            let _own = writ_core::own_writes::begin("converge");
            let format = resolve_format(format.as_deref(), &cwd, "json");
            cmd_converge(&cwd, &left_spec, &right_spec, &format, apply)
        }
        Commands::ConvergeAll {
            format,
            apply,
            dry_run,
            strategy,
            auto_resolve,
        } => {
            let _own = writ_core::own_writes::begin("converge-all");
            let format = resolve_format(format.as_deref(), &cwd, "json");
            let strategy = resolve_strategy(strategy.as_deref(), &cwd);
            cmd_converge_all(&cwd, &format, apply, dry_run, &strategy, auto_resolve)
        }
        Commands::ConvergeWorkspaces {
            workspaces,
            format,
            strategy,
            dry_run,
        } => {
            let format = resolve_format(format.as_deref(), &cwd, "json");
            cmd_converge_workspaces(&cwd, &workspaces, &format, &strategy, dry_run)
        }
        Commands::Spec { action } => match action {
            SpecCommands::Add {
                summary,
                summary_flag,
                id,
                title,
                description,
                acceptance_criteria,
                design_notes,
                tech_stack,
                agent,
                claim,
                scope,
            } => cmd_spec_add(
                &cwd,
                summary.or(summary_flag).as_deref(),
                id.as_deref(),
                title.as_deref(),
                &description,
                acceptance_criteria,
                design_notes,
                tech_stack,
                agent.as_deref(),
                claim,
                scope,
            ),
            SpecCommands::Status { state, format } => {
                cmd_spec_status(&cwd, state.as_deref(), &format)
            }
            SpecCommands::Cancel { id } => cmd_spec_cancel(&cwd, &id),
            SpecCommands::Done {
                id,
                summary,
                agent,
                paths,
                no_seal,
                force,
                allow_removals,
            } => with_doctor_notice(
                &cwd,
                cmd_spec_done(
                    &cwd,
                    id.as_deref(),
                    summary,
                    agent.as_deref(),
                    paths,
                    no_seal,
                    force,
                    allow_removals,
                ),
            ),
            SpecCommands::Complete { id } => cmd_spec_complete(&cwd, &id),
            SpecCommands::Show { id, format } => cmd_spec_show(&cwd, &id, &format),
            SpecCommands::Update {
                id,
                status,
                depends_on,
                file_scope,
                acceptance_criteria,
                design_notes,
                tech_stack,
                format,
            } => cmd_spec_update(
                &cwd,
                &id,
                status,
                depends_on,
                file_scope,
                acceptance_criteria,
                design_notes,
                tech_stack,
                &format,
            ),
            SpecCommands::Reopen { id } => cmd_spec_reopen(&cwd, &id),
            SpecCommands::Claim { id, agent } => cmd_spec_claim(&cwd, &id, agent.as_deref()),
            SpecCommands::Release {
                id,
                agent,
                stale,
                force,
            } => cmd_spec_release(&cwd, &id, agent.as_deref(), stale, force),
            SpecCommands::Assign { id, workspace } => cmd_spec_assign(&cwd, &id, &workspace),
            SpecCommands::Unassign { id } => cmd_spec_unassign(&cwd, &id),
        },
        Commands::Bridge { action } => match action {
            BridgeCommands::Import {
                git_ref,
                agent,
                format,
            } => cmd_bridge_import(&cwd, &git_ref, &agent, &format),
            BridgeCommands::Export {
                branch,
                pr_body,
                format,
            } => cmd_bridge_export(&cwd, &branch, pr_body, &format),
            BridgeCommands::Status { format } => cmd_bridge_status(&cwd, &format),
        },
        Commands::Push { remote, format } => cmd_push(&cwd, &remote, &format),
        Commands::Pull { remote, format } => cmd_pull(&cwd, &remote, &format),
        Commands::Remote { action } => match action {
            RemoteCommands::Init { path } => cmd_remote_init(&path),
            RemoteCommands::Add { name, path } => cmd_remote_add(&cwd, &name, &path),
            RemoteCommands::Remove { name } => cmd_remote_remove(&cwd, &name),
            RemoteCommands::List => cmd_remote_list(&cwd),
            RemoteCommands::Status { remote, format } => cmd_remote_status(&cwd, &remote, &format),
        },
        Commands::Verify {
            chain,
            all_chains,
            seal,
            format,
        } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_verify(&cwd, chain, all_chains, seal.as_deref(), &format)
        }
        Commands::Repair { dry_run, format } => {
            let format = resolve_format(format.as_deref(), &cwd, "human");
            cmd_repair(&cwd, dry_run, &format)
        }
        Commands::Agent { action } => match action {
            AgentCommands::Register {
                name,
                trust_level,
                scope,
                registered_by,
                format,
            } => cmd_agent_register(&cwd, &name, &trust_level, scope, &registered_by, &format),
            AgentCommands::List { format } => cmd_agent_list(&cwd, &format),
            AgentCommands::Show { name, format } => cmd_agent_show(&cwd, &name, &format),
            AgentCommands::Revoke {
                name,
                reason,
                compromise_timestamp,
            } => cmd_agent_revoke(&cwd, &name, &reason, compromise_timestamp.as_deref()),
            AgentCommands::Suspend { name } => cmd_agent_suspend(&cwd, &name),
            AgentCommands::Reactivate { name } => cmd_agent_reactivate(&cwd, &name),
            AgentCommands::Scope {
                name,
                add,
                remove,
                list,
                set,
            } => cmd_agent_scope(&cwd, &name, add, remove, list, set),
        },
        Commands::Security { action } => match action {
            SecurityCommands::Events {
                severity,
                event_type,
                limit,
                format,
            } => cmd_security_events(
                &cwd,
                severity.as_deref(),
                event_type.as_deref(),
                limit,
                &format,
            ),
        },
        Commands::Gc { action } => match action {
            GcCommands::Run {
                dry_run,
                yes,
                committed,
                force,
                keep_days,
                format,
            } => gc_store_precheck(&writ_core::locate::store_for(&cwd), dry_run, force).and_then(
                |()| {
                    if committed {
                        cmd_gc_committed(&cwd, dry_run, yes, keep_days, &format)
                    } else {
                        cmd_gc_run(&cwd, dry_run, yes, &format)
                    }
                },
            ),
            GcCommands::Status { format } => cmd_gc_status(&cwd, &format),
            GcCommands::Storage { format } => cmd_gc_storage(&cwd, &format),
            GcCommands::Audit { format } => cmd_gc_audit(&cwd, &format),
            GcCommands::Log { limit, format } => cmd_gc_log(&cwd, limit, &format),
        },
        Commands::Analytics { agent, format } => cmd_analytics(&cwd, agent.as_deref(), &format),
        Commands::Resolve {
            file,
            accept,
            all,
            format,
        } => cmd_resolve(&cwd, file, accept, all, &format),
        Commands::Config { action } => match action {
            ConfigCommands::Set { key, value, format } => {
                cmd_config_set(&cwd, &key, &value, &format)
            }
            ConfigCommands::Get { key, format } => cmd_config_get(&cwd, &key, &format),
            ConfigCommands::List { format } => cmd_config_list(&cwd, &format),
            ConfigCommands::Unset { key, format } => cmd_config_unset(&cwd, &key, &format),
        },
        Commands::Workspace { action } => match action {
            WorkspaceCommands::Create {
                name,
                path,
                specs,
                from,
            } => cmd_workspace_create(
                &cwd,
                &name,
                path.as_deref(),
                specs.as_deref(),
                from.as_deref(),
            ),
            WorkspaceCommands::List { format } => cmd_workspace_list(&cwd, &format),
            WorkspaceCommands::Status { name, format } => {
                cmd_workspace_status(&cwd, name.as_deref(), &format)
            }
            WorkspaceCommands::Delete {
                name,
                keep_files,
                force,
            } => cmd_workspace_delete(&cwd, &name, keep_files, force),
        },
        Commands::McpServe => cmd_mcp_serve(&cwd),
        Commands::SessionEnd => cmd_session_end(&cwd),
        Commands::Hook => cmd_hook(&cwd),
        Commands::Handoff {
            since,
            format,
            survival,
            commit,
        } => cmd_handoff(&cwd, since.as_deref(), &format, survival, commit.as_deref()),
        Commands::Why { path, format } => cmd_why(&cwd, &path, &format),
        Commands::McpInstall { desktop } => cmd_mcp_install(&cwd, desktop),
        Commands::Watch {
            interval,
            no_auto_converge,
            daemon,
            stop,
            status,
        } => cmd_watch(&cwd, interval, no_auto_converge, daemon, stop, status),
        Commands::Doctor {
            format,
            json,
            fix,
            allow_missing,
            survival,
        } => {
            let format = if json {
                "json".to_string()
            } else {
                format.unwrap_or_else(|| "human".to_string())
            };
            cmd_doctor(&cwd, &format, fix, &allow_missing, survival)
        }
    };

    if let Err(e) = result {
        // Fold review (2026-12-28): finish's closing line when it skipped a
        // worktree is printed as is, exit 1, no "error:" prefix.
        if let Some(plain) = e.downcast_ref::<finish::PlainExit>() {
            eprintln!("{plain}");
            process::exit(1);
        }
        // Finding 102: the own-line refusal carries the exact override command.
        let own_lines = e
            .downcast_ref::<writ_core::error::WritError>()
            .and_then(|w| {
                let paths = w.own_lines_paths().join(",");
                w.own_lines_message(&format!(
                    "{} --allow-removals {paths}",
                    current_command_line()
                ))
            });
        // Ruling 181: the foreign-line refusal, with the caller's command.
        let own_lines = own_lines.or_else(|| {
            e.downcast_ref::<writ_core::error::WritError>()
                .and_then(|w| w.foreign_lines_message())
        });
        let own_lines = own_lines.or_else(|| {
            e.downcast_ref::<writ_core::error::WritError>()
                .and_then(|w| unreadable_record_message(w, is_seal))
        });
        match own_lines {
            Some(msg) => eprintln!("{} {msg}", "error:".red().bold()),
            None => eprintln!("{} {e}", "error:".red().bold()),
        }
        if let Some(hint) = error_hint(e.as_ref()) {
            eprintln!("  {} {hint}", "hint:".yellow());
        }
        process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// Shared CLI helpers
// ---------------------------------------------------------------------------

/// Findings 301, 302: the Worktrees block of `writ status`, one line per git
/// worktree: its id, directory, branch, sealed path count and fold state.
/// Absent when there are none.
fn print_worktrees_block(worktrees: &[writ_core::worktree_status::WorktreeStatus]) {
    if worktrees.is_empty() {
        return;
    }
    println!();
    println!(
        "{}",
        "── Worktrees ───────────────────────────────────────".dimmed()
    );
    for w in worktrees {
        let n = w.sealed_paths;
        println!(
            "  {}  {}  branch {}  {} sealed path{}  {}",
            w.id,
            w.path,
            w.branch.as_deref().unwrap_or("(detached)"),
            n,
            if n == 1 { "" } else { "s" },
            w.state_text()
        );
    }
}

/// Findings 267, 268: the directory every command runs from. `writ init`
/// inside a linked git worktree is refused here, before anything is
/// written. Every other command except init and uninit runs from the
/// checkout top [`writ_core::locate::discover`] finds (a subdirectory's
/// checkout, a worktree, `WRIT_DIR`), and a path the user typed is taken
/// relative to the directory they typed it in.
fn locate_checkout(command: &mut Commands, cwd: PathBuf) -> PathBuf {
    if matches!(command, Commands::Init { .. } | Commands::Install { .. }) {
        if let Err(e) = Repository::refuse_init_in_worktree(&cwd) {
            eprintln!("{} {e}", "error:".red().bold());
            process::exit(1);
        }
        return cwd;
    }
    // A `writ workspace` directory names its workspace with a pointer file;
    // `Repository::open_from_dir` follows it from exactly this directory.
    if matches!(
        command,
        Commands::Uninit { .. } | Commands::Uninstall { .. }
    ) || cwd.join(".writ-workspace").exists()
    {
        return cwd;
    }
    let Ok(loc) = writ_core::locate::discover(&cwd) else {
        return cwd;
    };
    if loc.root != cwd {
        rebase_typed_paths(command, &loc.root, &cwd);
    }
    loc.root
}

/// Rewrite the paths a command was given, typed relative to `cwd`, as
/// paths relative to the checkout top `root` (finding 268, CC note 1).
fn rebase_typed_paths(command: &mut Commands, root: &Path, cwd: &Path) {
    let one = |p: &mut String| {
        let dir = p.ends_with('/');
        let mut r = writ_core::locate::relative_to_root(root, cwd, p);
        if dir && !r.ends_with('/') {
            r.push('/');
        }
        *p = r;
    };
    let many = |ps: &mut Option<Vec<String>>| {
        for p in ps.iter_mut().flatten() {
            one(p);
        }
    };
    match command {
        Commands::Seal { paths, .. } => many(paths),
        Commands::Restore { paths, .. } => many(paths),
        Commands::Diff { file, .. } => {
            if let Some(f) = file {
                one(f);
            }
        }
        Commands::Why { path, .. } => one(path),
        Commands::Spec {
            action: SpecCommands::Done { paths, .. },
        } => many(paths),
        _ => {}
    }
}

/// Finding 227 (ruling, item 7): the 218 text "seal refused: ..." is a
/// seal's; any other command that meets an unreadable spec record (spec
/// show, spec done, spec claim, ...) says only that the record could not be
/// read, with the file and the error. None leaves the error as it is.
fn unreadable_record_message(err: &writ_core::error::WritError, is_seal: bool) -> Option<String> {
    match err {
        writ_core::error::WritError::SpecUnreadable { spec_id, detail } if !is_seal => Some(
            format!("the record of spec '{spec_id}' could not be read ({detail})"),
        ),
        _ => None,
    }
}

/// The invoking command line, shell-quoted, with the binary shown as `writ`.
fn current_command_line() -> String {
    let quote = |a: String| {
        if !a.is_empty()
            && a.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./,=:@+".contains(c))
        {
            a
        } else {
            format!("'{}'", a.replace('\'', "'\\''"))
        }
    };
    std::iter::once("writ".to_string())
        .chain(std::env::args().skip(1).map(quote))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Resolve the effective output format using the full config resolution chain:
/// CLI flag > WRIT_FORMAT env var > project config > global config > default.
/// Finding 236 iii: a seal records the status it was sealed with. When its
/// spec's status is now different, the log line says the recorded one is
/// the status at seal time and names the spec's current one, so a done
/// spec's seal does not read as still in progress.
fn seal_status_note(sealed: &TaskStatus, spec: Option<&writ_core::spec::Spec>) -> String {
    use writ_core::spec::SpecStatus;
    let Some(spec) = spec else {
        return String::new();
    };
    let same = matches!(
        (sealed, &spec.status),
        (TaskStatus::InProgress, SpecStatus::InProgress)
            | (TaskStatus::Complete, SpecStatus::Complete)
            | (TaskStatus::Blocked, SpecStatus::Blocked)
    );
    if same {
        return String::new();
    }
    let now = match spec.status {
        SpecStatus::Pending => "pending",
        SpecStatus::InProgress => "in progress",
        SpecStatus::Complete => "complete",
        SpecStatus::Blocked => "blocked",
    };
    format!(" (at seal time; spec {} is now {now})", spec.id)
}

/// Finding 236 i: `writ status` at a terminal is for a person. With no
/// `--format` flag and no `WRIT_FORMAT`, a terminal gets the human layout;
/// the project's `[output] format` (which `writ init` writes for every
/// project) is a default for piped output, not a person's choice, so it
/// applies only when stdout is not a terminal.
fn status_format(explicit: Option<&str>, cwd: &Path) -> String {
    let env_set = std::env::var("WRIT_FORMAT").is_ok_and(|v| !v.is_empty());
    if explicit.is_none() && !env_set && std::io::stdout().is_terminal() {
        return "human".to_string();
    }
    resolve_format(explicit, cwd, "human")
}

fn resolve_format(explicit: Option<&str>, cwd: &Path, fallback: &str) -> String {
    if let Some(f) = explicit {
        return f.to_string();
    }

    // Check WRIT_FORMAT environment variable
    if let Ok(env_fmt) = std::env::var("WRIT_FORMAT") {
        if !env_fmt.is_empty() {
            if format::is_valid_format(&env_fmt)
                || matches!(env_fmt.as_str(), "human" | "brief" | "commit" | "pr")
            {
                return env_fmt;
            }
            eprintln!(
                "warning: WRIT_FORMAT='{}' is not a recognized format, ignoring",
                env_fmt
            );
        }
    }

    // Load project config (from .writ/config.toml or migrated settings.json)
    let project = Repository::open_from_dir(cwd)
        .ok()
        .and_then(|r| ProjectConfig::load(r.writ_dir()).ok())
        .unwrap_or_default();

    // Load global config (~/.writ/config)
    let global = GlobalConfig::load().unwrap_or_default();

    config::resolve_output_format(None, &project, &global, fallback)
}

/// Resolve the project name from config, falling back to directory name.
fn resolve_project_name(cwd: &Path) -> Option<String> {
    Repository::open_from_dir(cwd)
        .ok()
        .and_then(|r| {
            ProjectConfig::load(r.writ_dir())
                .ok()
                .and_then(|c| c.project.and_then(|p| p.name))
        })
        .or_else(|| {
            cwd.file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string())
        })
}

/// Create a formatter by name, injecting project context for TOON headers.
fn make_formatter(name: &str, cwd: &Path) -> Option<Box<dyn format::OutputFormatter>> {
    let project_name = resolve_project_name(cwd);
    format::formatter_for_project(name, project_name.as_deref())
}

/// Finding 190: a spec's phrase in the finish subject. The first sentence
/// of the agent's closing summary when `spec done -s` gave one (a summary
/// that is not the title standing in, finding 68), else the title.
fn subject_phrase(spec: &writ_core::spec::Spec) -> String {
    spec.completion_summary
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != spec.title.trim())
        .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(writ_core::auto_seal::prompt_title)
        .map(|p| subject_cut(&p))
        .unwrap_or_else(|| subject_cut(&spec.title))
        // Finding 270: an auto spec's title is its work (`auto: Edit
        // app.py`); the subject is "writ: Edit app.py", not "writ: auto: ...".
        .trim_start_matches("auto: ")
        .to_string()
}

/// Finding 238: a phrase cut to a word boundary (an auto spec title from a
/// prompt, `prompt_title`) ends the commit subject without its ellipsis or
/// a trailing comma, colon or dash. Spec titles keep the ellipsis elsewhere.
fn subject_cut(phrase: &str) -> String {
    match phrase.strip_suffix('…') {
        Some(cut) => cut
            .trim_end()
            .trim_end_matches([',', ';', ':', '-'])
            .trim_end()
            .to_string(),
        None => phrase.to_string(),
    }
}

/// Finding 216: the spec whose phrase leads the finish subject: the one
/// with the most seals in the range (all seals of a committable spec are
/// uncommitted), ties in listed order. A 0 seal spec leads only when no
/// spec has a seal, and a 0 seal auto spec never does (`None`: the caller
/// says "writ changes").
fn subject_lead(specs: &[&writ_core::spec::Spec], seal_counts: &[usize]) -> Option<String> {
    let best = specs
        .iter()
        .zip(seal_counts)
        .enumerate()
        .filter(|(_, (s, n))| **n > 0 || s.auto.is_none())
        // max_by_key keeps the last of equals; key on the reversed index
        // so the first listed wins a tie.
        .max_by_key(|(i, (_, n))| (**n, std::cmp::Reverse(*i)))?;
    Some(subject_phrase(best.1 .0))
}

/// Resolve the acting agent's ID through the one core resolver (S.3).
///
/// Priority: explicit --agent > WRIT_AGENT_ID > settings.default_agent >
/// framework session variable > "human". See
/// [`writ_core::agent::resolve_agent_id`].
fn resolve_agent(explicit: Option<&str>, cwd: &Path) -> String {
    let repo = Repository::open_from_dir(cwd).ok();
    let default_agent = repo
        .as_ref()
        .and_then(|r| r.settings().default_agent.clone());
    let resolved = writ_core::agent::resolve_agent_id_in(
        explicit,
        default_agent.as_deref(),
        true,
        repo.as_ref().map(|r| r.writ_dir()),
    );
    match repo {
        Some(ref r) => session_command_identity(r, resolved),
        None => resolved.id,
    }
}

/// Finding 202: an identity that came from Claude Code's session variable
/// (no --agent, no WRIT_AGENT_ID, no default) is the parent's, even in a
/// subagent's shell. Resolve it by the open hook window that runs this
/// command ([`writ_core::auto_seal::command_identity`]) and say which
/// identity the command ran as, once per process.
fn session_command_identity(
    repo: &Repository,
    resolved: writ_core::agent::ResolvedIdentity,
) -> String {
    use writ_core::agent::IdentitySource;
    static DONE: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    let IdentitySource::Framework(ref var) = resolved.source else {
        return resolved.id;
    };
    let Some(session) = std::env::var(var).ok().filter(|s| !s.is_empty()) else {
        return resolved.id;
    };
    let (parent, id) = DONE.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let r =
            writ_core::auto_seal::command_identity(repo.writ_dir(), &resolved.id, &session, &args);
        if let Some(note) = r.note {
            eprintln!("{note}");
        }
        (resolved.id.clone(), r.id)
    });
    if *parent == resolved.id {
        id.clone()
    } else {
        resolved.id
    }
}

/// The agent identity from the environment alone (WRIT_AGENT_ID or a
/// framework session variable), or None for a human at a terminal. Used to
/// decide agent-only enforcement (C.13, C.14), never to pick a different ID
/// than [`resolve_agent`].
fn detect_agent_from_env() -> Option<String> {
    let r = writ_core::agent::resolve_agent_id(None, None, true);
    r.is_agent().then_some(r.id)
}

/// Check if `writ context` was run recently by reading the `.writ/.context_token` file.
/// Returns true if the token exists and is less than 4 hours old.
fn check_context_token(cwd: &Path) -> bool {
    let token_path = writ_core::locate::store_for(&cwd).join(".context_token");
    match std::fs::read_to_string(&token_path) {
        Ok(ts) => {
            if let Ok(token_time) = ts.trim().parse::<i64>() {
                let now = chrono::Utc::now().timestamp();
                now - token_time < 4 * 3600
            } else {
                false
            }
        }
        Err(_) => false,
    }
}

/// Resolve the effective convergence strategy.
fn resolve_strategy(explicit: Option<&str>, cwd: &Path) -> String {
    if let Some(s) = explicit {
        return s.to_string();
    }
    Repository::open_from_dir(cwd)
        .ok()
        .and_then(|r| r.settings().convergence.strategy.clone())
        .unwrap_or_else(|| "escalate".to_string())
}

/// `writ finish --accept-removals <seal>...`: record each seal's captured
/// removals as accepted (survival tier) before the finish runs.
fn accept_captured_removals(
    cwd: &Path,
    seals: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    if seals.is_empty() {
        return Ok(());
    }
    let repo = Repository::open_from_dir(cwd)?;
    for seal in seals {
        let id = writ_core::convergence::survival::accept_removals(&repo, seal)?;
        println!(
            "accepted the captured removals of seal {}",
            &id[..id.len().min(12)]
        );
    }
    Ok(())
}

/// Return an actionable hint for a given error, or None if no hint is needed.
fn error_hint(err: &(dyn std::error::Error + 'static)) -> Option<String> {
    // Finding 102: the own-line refusal already names both choices.
    if let Some(
        writ_core::error::WritError::OwnLinesRemoved { .. }
        | writ_core::error::WritError::ForeignLinesRemoved { .. },
    ) = err.downcast_ref::<writ_core::error::WritError>()
    {
        return None;
    }
    let msg = err.to_string();

    if msg.contains("not a writ repository") {
        return Some("run `writ init` to create one".into());
    }
    if msg.contains(".writ/ already exists") {
        return Some(
            "this directory already has writ initialized — use `writ uninit` first to start fresh"
                .into(),
        );
    }
    if msg.contains("no changes to seal") {
        return Some(
            "your working directory matches the last seal. This can happen if:\n  \
             — another agent in the same directory sealed your files first\n  \
             — your changes were already captured by a previous seal\n  \
             Use `--allow-empty` to create a metadata-only seal."
                .into(),
        );
    }
    if msg.contains("seal not found") {
        return Some("use `writ log` to see available seal IDs (prefix match supported)".into());
    }
    if msg.contains("spec not found") {
        return Some(
            "use `writ spec status` to see available specs, or try a different slug/ID prefix"
                .into(),
        );
    }
    if msg.contains("multiple specs match") {
        return Some("use the full spec ID (12 hex chars) to disambiguate".into());
    }
    if msg.contains("agent not found") {
        return Some("use `writ agent list` to see registered agents".into());
    }
    if msg.contains("could not acquire repository lock") {
        return Some(
            "another writ process may be running — wait or remove `.writ/lock` if stale".into(),
        );
    }
    if msg.contains("no git repository found") {
        return Some("run `git init` first, then `writ init`".into());
    }
    if msg.contains("would lose sealed lines") {
        return Some(
            "inspect the listed seals with `writ show <seal> --diff`, reopen the spec with `writ spec reopen <spec>`, restore the lines, seal, and finish again".into(),
        );
    }
    if msg.contains("unresolved conflicts") {
        return Some(
            "preview with `writ converge-all --dry-run`, resolve the listed files, seal, and finish again".into(),
        );
    }
    if msg.contains("push rejected") || msg.contains("Push rejected") {
        return Some("pull first with `writ pull`, resolve, then push again".into());
    }
    if msg.contains("Pull detected diverged") {
        return Some(
            "use `writ converge-all --apply` to merge diverged branches after pulling".into(),
        );
    }
    if msg.contains("remote not found") {
        return Some("use `writ remote list` to see configured remotes".into());
    }
    if msg.contains("path rejected (traversal)") {
        return Some(
            "writ does not allow absolute paths or `..` — use relative paths within the project"
                .into(),
        );
    }
    if msg.contains("decompression bomb") {
        return Some(
            "this object decompresses beyond the safety limit — it may be corrupted".into(),
        );
    }
    // WV.8: When a spec already exists and we're inside a workspace, hint about using it.
    if msg.contains("already exists") && msg.contains("spec '") {
        // Extract spec ID from "spec 'foo' already exists"
        if let Some(start) = msg.find("spec '").map(|i| i + 6) {
            if let Some(end) = msg[start..].find('\'').map(|i| i + start) {
                let spec_id = &msg[start..end];
                // Check if we're in a workspace that has this spec assigned
                if let Ok(cwd) = std::env::current_dir() {
                    let ws_pointer = cwd.join(".writ-workspace");
                    if ws_pointer.exists() {
                        return Some(format!(
                            "this spec is assigned to your workspace — use it with:\n  \
                             writ seal -s \"your summary\" --spec {spec_id}"
                        ));
                    }
                }
            }
        }
    }

    None
}

/// Create a cyan braille spinner with the given message (C-2 dedup).
fn make_spinner(msg: &str) -> indicatif::ProgressBar {
    let sp = indicatif::ProgressBar::new_spinner();
    sp.set_style(
        indicatif::ProgressStyle::with_template("{spinner:.cyan} {msg}")
            .unwrap()
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"),
    );
    sp.set_message(msg.to_string());
    sp.enable_steady_tick(std::time::Duration::from_millis(80));
    sp
}

/// Color an integration risk level string (C-3 dedup).
fn color_risk_level(level: &str) -> colored::ColoredString {
    match level {
        "low" => level.to_uppercase().green(),
        "medium" => level.to_uppercase().yellow(),
        "high" => level.to_uppercase().red(),
        _ => level.to_uppercase().normal(),
    }
}

/// Findings 237 and 239: the files `writ init` generates; one list in core.
use writ_core::template::GENERATED_PATHS;

/// Finding 239: one line when git lists untracked files under
/// [`GENERATED_PATHS`]; `None` when it lists none or git cannot be run.
fn generated_untracked_line(root: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["ls-files", "--others", "--exclude-standard", "--"])
        .args(GENERATED_PATHS)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let n = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    (n > 0).then(|| {
        format!(
            "{n} generated files are not committed; git add {} if teammates should have them",
            GENERATED_PATHS.join(" ")
        )
    })
}

/// Identities with a public key in `.writ/keys` (empty when there is none).
fn signing_key_names(cwd: &Path) -> std::collections::BTreeSet<String> {
    std::fs::read_dir(writ_core::locate::store_for(&cwd).join("keys"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".pub"))
                .map(str::to_string)
        })
        .collect()
}

/// Item 5 (CC's ruling): one line naming the keys this run made, the
/// identities first and writ's own convergence key second; nothing when
/// the run made none.
fn key_line(
    before: &std::collections::BTreeSet<String>,
    after: &std::collections::BTreeSet<String>,
) -> Option<String> {
    const ENGINE: &str = "convergence";
    let made: Vec<&str> = after.difference(before).map(String::as_str).collect();
    let engine = made.contains(&ENGINE);
    let ids: Vec<&str> = made.into_iter().filter(|n| *n != ENGINE).collect();
    let where_ = "(.writ/keys)";
    match (ids.is_empty(), engine) {
        (true, false) => None,
        (true, true) => Some(format!(
            "signing key generated for writ's convergence engine {where_}"
        )),
        (false, true) => Some(format!(
            "signing keys generated for {} and for writ's convergence engine {where_}",
            ids.join(", ")
        )),
        (false, false) if ids.len() == 1 => {
            Some(format!("signing key generated for {} {where_}", ids[0]))
        }
        (false, false) => Some(format!(
            "signing keys generated for {} {where_}",
            ids.join(", ")
        )),
    }
}

fn cmd_init(
    cwd: &PathBuf,
    format: &str,
    profile: &str,
    spec_id: Option<String>,
    spec_title: Option<String>,
    spec_description: Option<String>,
    opts: init::InitOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    // Init guard: detect if we're inside a parallel workspace directory.
    let pointer_path = cwd.join(".writ-workspace");
    if pointer_path.exists() {
        if let Ok(pointer) = writ_core::workspace::parse_workspace_pointer(&pointer_path) {
            eprintln!(
                "error: This directory is a writ workspace (parent: {}).",
                pointer.parent
            );
            eprintln!("  Writ commands work here automatically — no init needed.");
            eprintln!(
                "  To reinitialize the parent project: cd {} && writ init",
                std::path::Path::new(&pointer.parent)
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| pointer.parent.clone())
            );
            std::process::exit(1);
        }
    }

    // Item 5 key line: the keys that exist before this run, so the run can
    // name only the ones it made.
    let keys_before = signing_key_names(cwd);

    // Phase 1+2: Interactive flow collects user preferences via prompts.
    let mut plan = init::plan_init(&opts)?;
    let writ_dir = writ_core::locate::store_for(&cwd);
    let config_path = writ_dir.join("config.toml");
    // Finding 82: a rerun keeps the existing config; see init::rerun_config.
    let rerun_text = if plan.scan.writ_already_initialized {
        std::fs::read_to_string(&config_path).ok()
    } else {
        None
    };
    if let Some(existing) = &rerun_text {
        let planned = [plan.enable_claude, plan.enable_codex, plan.enable_generic];
        let (_, enables) = init::rerun_config(existing, planned, &plan.project_config, &opts);
        [plan.enable_claude, plan.enable_codex, plan.enable_generic] = enables;
    }

    // Execute: create .writ/, import baseline.
    // Finding 71: a rerun refreshes generated files and never seals.
    let result = Repository::init_project_with(cwd, false)?;

    // Save GC config from the selected profile (a rerun keeps an existing one).
    if rerun_text.is_none() || !writ_dir.join("gc").join("config.json").exists() {
        let gc_config = writ_core::gc::GcConfig::from_profile(profile)?;
        gc_config.save(&writ_dir)?;
    }

    match &rerun_text {
        // Rerun: only the keys this command's flags asked to change.
        Some(existing) => {
            let planned = [!opts.no_claude, !opts.no_codex, !opts.no_generic];
            let (text, _) = init::rerun_config(existing, planned, &plan.project_config, &opts);
            if &text != existing {
                writ_core::fsutil::atomic_write(&config_path, text.as_bytes())?;
            }
        }
        None => {
            // Save the project config from the interactive flow.
            plan.project_config.save(&writ_dir)?;
            // MS.30: Append commented [watch] section for discoverability.
            append_watch_config_comment(&config_path);
        }
    }

    // Finding 39: .writ/ is git-ignored in every mode, --bare included;
    // otherwise `git add -A` would commit the whole store.
    if let Err(e) = writ_core::hooks::append_gitignore(cwd) {
        eprintln!("{} .gitignore: {}", "warning:".yellow().bold(), e);
    }

    // Install framework hooks based on user selections (not just auto-detection).
    // LE-7: Collect and display hook errors instead of silently discarding them.
    if !opts.bare {
        let mut hook_warnings: Vec<String> = Vec::new();
        if plan.enable_claude {
            if let Err(e) = writ_core::hooks::hook_claude_code(cwd) {
                hook_warnings.push(format!("Claude Code hook: {}", e));
            }
        }
        if plan.enable_codex {
            if let Err(e) = writ_core::hooks::hook_codex(cwd) {
                hook_warnings.push(format!("Codex hook: {}", e));
            }
        } else if let Err(e) = writ_core::hooks::refresh_agents_md_block(cwd) {
            // Finding 184: an existing writ block is refreshed regardless.
            hook_warnings.push(format!("AGENTS.md: {}", e));
        }
        if plan.enable_generic {
            if let Err(e) = writ_core::hooks::hook_generic(cwd) {
                hook_warnings.push(format!("Generic hook: {}", e));
            }
        }
        // MCP.6: Generate .mcp.json when Claude Code is enabled.
        if plan.enable_claude {
            if let Err(e) = generate_mcp_json(cwd, true) {
                hook_warnings.push(format!(".mcp.json: {}", e));
            }
        }
        if let Err(e) = writ_core::hooks::record_generated_by(cwd) {
            hook_warnings.push(format!("version.toml: {e}"));
        }
        for warning in &hook_warnings {
            eprintln!("{} {}", "warning:".yellow().bold(), warning);
        }

        // Post-init baseline seal: capture all generated files (skills, slash
        // commands, CLAUDE.md, .mcp.json, etc.) so that specs created after
        // init have a genesis tree that includes these files. Without this,
        // every agent's first seal shows 20+ init artifacts as "new files."
        // Finding 71: only on a first init. A rerun is a refresh of the
        // generated files and never seals; refreshed files show as pending.
        if result.initialized && (result.git_imported || result.already_imported) {
            let repo = Repository::open_from_dir(cwd)?;
            let bridge_agent = writ_core::seal::AgentIdentity {
                id: "writ-bridge".to_string(),
                agent_type: writ_core::seal::AgentType::Agent,
            };
            match repo.seal(
                bridge_agent,
                "post-init baseline (captures generated files)".to_string(),
                None,
                writ_core::seal::TaskStatus::Complete,
                writ_core::seal::Verification::default(),
                true, // allow_empty in case no new files were generated
            ) {
                Ok(_) => {}
                // Best effort: init still succeeds, but say so.
                Err(e) => eprintln!(
                    "{} post-init baseline seal not made: {e}",
                    "warning:".yellow().bold()
                ),
            }
        }
    }

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        _ => {
            println!();
            if result.initialized {
                println!("{} Initialized .writ/", "✓".green());
            } else {
                println!("{} Reinitialized .writ/ (seals preserved)", "✓".green());
            }

            if result.git_imported {
                let seal_short = result
                    .imported_seal_id
                    .as_deref()
                    .map(|s| &s[..12.min(s.len())])
                    .unwrap_or("?");
                let files = result.imported_files.unwrap_or(0);
                let branch = result.git_branch.as_deref().unwrap_or("(detached)");
                let head = result.git_head_short.as_deref().unwrap_or("unknown");

                if result.reimported {
                    println!(
                        "{} Re-imported git baseline ({} @ {}, {} files, seal {})",
                        "✓".green(),
                        branch,
                        head,
                        files,
                        seal_short
                    );
                } else {
                    println!(
                        "{} Imported git baseline ({} @ {}, {} files, seal {})",
                        "✓".green(),
                        branch,
                        head,
                        files,
                        seal_short
                    );
                }
            } else if result.already_imported {
                println!("{} Git baseline already synced", "✓".green());
            } else if let Some(ref why) = result.import_skipped_reason {
                println!("{} {why}", "·".dimmed());
            }
            if !result.initialized {
                println!(
                    "{} Refreshed generated files only; nothing was sealed",
                    "✓".green()
                );
            }

            // Warn if working directory has changes not in git (stale from a
            // previous failed session). Only on reinit — fresh init won't have
            // this problem.
            if !result.initialized {
                if let Ok(output) = std::process::Command::new("git")
                    .args(["diff", "--stat", "HEAD"])
                    .current_dir(cwd)
                    .output()
                {
                    let diff_output = String::from_utf8_lossy(&output.stdout);
                    if !diff_output.trim().is_empty() {
                        let line_count = diff_output.lines().count();
                        // Last line of git diff --stat is the summary; file lines are above it.
                        let file_count = if line_count > 1 {
                            line_count - 1
                        } else {
                            line_count
                        };
                        println!(
                            "{} Working directory has {} file(s) changed since last git commit",
                            "⚠".yellow(),
                            file_count
                        );
                        // Finding 293: never suggest reverting the working
                        // tree here: it would undo the hooks this run just
                        // rewrote and any sealed, uncommitted work.
                        println!(
                            "  {} `writ status` shows which of them are sealed work; reverting them with git would also undo the files init just wrote",
                            "→".yellow()
                        );
                    }
                }
            }

            if plan.enable_claude {
                println!("{} Claude Code integration configured", "✓".green());
                let mut files = vec![
                    "CLAUDE.md",
                    ".claude/settings.json",
                    ".claude/commands/",
                    ".claude/skills/",
                ];
                if cwd.join(".mcp.json").exists() {
                    files.push(".mcp.json");
                }
                println!(
                    "  {} writing {} {}",
                    "→".green(),
                    files.join(", "),
                    init::framework_write_reason(
                        &plan.scan,
                        writ_core::hooks::Framework::ClaudeCode,
                        "--no-claude"
                    )
                );
                println!(
                    "  {} Agent permissions: Bash(writ *), mcp__writ__*",
                    "→".green()
                );
                println!(
                    "  {} Agent directive: writ usage instruction added",
                    "→".green()
                );
                println!(
                    "  {} Prompt hook: writ context injected at conversation start",
                    "→".green()
                );
                if cwd.join(".mcp.json").exists() {
                    println!(
                        "  {} MCP server: .mcp.json (native tool integration)",
                        "→".green()
                    );
                }
            }
            if plan.enable_codex {
                println!("{} Codex / OpenAI integration configured", "✓".green());
                println!(
                    "  {} writing AGENTS.md {}",
                    "→".green(),
                    init::framework_write_reason(
                        &plan.scan,
                        writ_core::hooks::Framework::Codex,
                        "--no-codex"
                    )
                );
            }
            if plan.enable_generic {
                println!("{} Generic agent instructions created", "✓".green());
            }

            if result.writignore_created {
                println!("{} Created .writignore", "✓".green());
            }

            let output_fmt = plan.project_config.output_format().unwrap_or("json");
            println!("{} Output format: {}", "✓".green(), output_fmt);

            // W.25: Show workflow mode in init output.
            let commit_mode = plan.project_config.commit_mode().unwrap_or("user");
            let mode_desc = match commit_mode {
                "user" => "run `writ finish` to promote completed work to git",
                "auto" => "fully autonomous commits",
                _ => "",
            };
            println!(
                "{} Workflow: {} mode ({})",
                "✓".green(),
                commit_mode,
                mode_desc
            );

            if let Some(line) = key_line(&keys_before, &signing_key_names(cwd)) {
                println!("{} {line}", "✓".green());
            }

            if let Some(ref err) = result.import_error {
                eprintln!("{} Import error: {}", "✗".red(), err);
            }

            println!();
            println!(
                "{}",
                "Ready. Agents in this directory will use writ automatically.".bold()
            );
            // Finding 320: before they are committed, a git worktree made
            // from a commit lacks the hooks, so nothing there is sealed.
            if generated_untracked_line(cwd).is_some() {
                println!("A git worktree made before you commit these files runs no writ hooks.");
            }
            // Finding 237: the last line says whose the generated files are.
            println!(
                "The files writ generated ({}) are yours to commit with git if teammates should have them.",
                GENERATED_PATHS.join(", ")
            );
        }
    }

    // Create a spec if --spec was provided.
    // When creating via --spec, the user-supplied ID is used as-is (legacy path).
    // The slug is set to the same value for backward compatibility.
    if let Some(ref id) = spec_id {
        let repo = Repository::open_from_dir(cwd)?;
        let title = spec_title.as_deref().unwrap_or(id);
        let desc = spec_description.as_deref().unwrap_or("");
        let spec = Spec::with_slug(id.clone(), id.clone(), title.to_string(), desc.to_string());
        repo.add_spec(&spec)?;
        if format != "json" {
            println!("spec: created '{}' ({})", id, title);
        }
    }

    Ok(())
}

fn cmd_uninit(
    cwd: &Path,
    force: bool,
    keep_writignore: bool,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // Check if .writ/ exists at all.
    if !writ_core::locate::store_for(&cwd).exists() {
        if format == "json" {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "error": "no writ repository found"
                }))?
            );
        } else {
            eprintln!("error: no writ repository found in current directory");
        }
        process::exit(1);
    }

    if !force {
        // Preview what will be removed.
        let repo = Repository::open_from_dir(cwd).ok();
        let seal_count = repo
            .as_ref()
            .and_then(|r| r.log().ok())
            .map(|s| s.len())
            .unwrap_or(0);
        let tracked = repo
            .as_ref()
            .and_then(|r| r.state().ok())
            .map(|s| s.tracked_count)
            .unwrap_or(0);

        eprintln!("warning: this will remove writ from this project");
        eprintln!(
            "  .writ/ directory ({} seal(s), {} tracked file(s))",
            seal_count, tracked
        );
        if !keep_writignore && cwd.join(".writignore").exists() {
            eprintln!("  .writignore");
        }
        eprintln!("  framework hooks (CLAUDE.md sections, command files, AGENTS.md sections)");
        eprintln!();
        eprintln!("  note: this does NOT affect git or your source files");
        eprint!("continue? [y/N] ");

        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            eprintln!("uninit cancelled");
            return Ok(());
        }
    }

    let result = Repository::uninstall(cwd, keep_writignore)?;
    let mcp_removed = remove_mcp_json(cwd);

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&result)?),
        _ => {
            if result.writ_dir_removed {
                println!(
                    "removed .writ/ ({} seal(s), {} tracked file(s))",
                    result.seals_existed, result.tracked_files
                );
            }

            if result.writignore_removed {
                println!("removed .writignore");
            }

            match mcp_removed {
                McpRemoval::Deleted => println!("removed .mcp.json"),
                McpRemoval::EntryRemoved => {
                    println!("removed writ from .mcp.json (other servers kept)")
                }
                McpRemoval::KeptTracked => {
                    println!("kept .mcp.json (committed to git; edit it to remove writ)")
                }
                McpRemoval::Untouched => {}
            }

            for hook in &result.hooks_removed {
                for f in &hook.files_removed {
                    println!("  - {f}");
                }
                for f in &hook.files_updated {
                    println!("  ~ {f} (writ section removed)");
                }
            }

            for w in &result.warnings {
                eprintln!("warning: {w}");
            }

            println!();
            println!("writ has been removed. your source files and git history are untouched.");
            println!("to reinitialize: writ init");
        }
    }

    Ok(())
}

fn cmd_state(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let state = repo.state()?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&state)?);
        }
        "json-compact" => {
            println!("{}", serde_json::to_string(&state)?);
        }
        "brief" => {
            println!("{}", state.brief());
        }
        _ => {
            if state.is_clean() {
                println!("{}", "nothing to seal — working directory clean".dimmed());
                println!("  tracked: {} file(s)", state.tracked_count);
            } else {
                println!(
                    "{} change(s) detected ({} tracked):\n",
                    state.changes.len().to_string().bold(),
                    state.tracked_count
                );
                for f in &state.changes {
                    match f.status {
                        writ_core::state::FileStatus::New => {
                            println!("  {}  {}", "+  new".green(), f.path.green());
                        }
                        writ_core::state::FileStatus::Modified => {
                            println!("  {}  {}", "~  mod".yellow(), f.path.yellow());
                        }
                        writ_core::state::FileStatus::Deleted => {
                            println!("  {}  {}", "-  del".red(), f.path.red());
                        }
                    };
                }
            }
        }
    }

    Ok(())
}

fn cmd_task_create(
    cwd: &Path,
    title: &str,
    id: Option<String>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // WV.5: Warn if running from inside an existing workspace.
    let ws_pointer = cwd.join(".writ-workspace");
    if ws_pointer.exists() {
        eprintln!(
            "{} you're inside an existing workspace.",
            "warning:".yellow().bold()
        );
        eprintln!("  Creating a task here would create a nested workspace.");
        eprintln!("  Run `writ task` from the main project directory instead.");
        eprintln!();
        // In non-interactive (no TTY), error out.
        if !std::io::stdin().is_terminal() {
            return Err("refusing to create nested workspace in non-interactive mode".into());
        }
        eprint!("  Continue anyway? [y/N]: ");
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            eprintln!("  Cancelled.");
            return Ok(());
        }
    }

    let repo = Repository::open_from_dir(cwd)?;
    let result = repo.create_task(title.to_string(), id)?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        _ => {
            println!(
                "{} {}",
                "task created:".green().bold(),
                result.spec_id.cyan()
            );
            println!(
                "  {} {}",
                "workspace:".dimmed(),
                result.workspace_path.display()
            );
            println!();
            println!("  Launch an agent in this workspace:");
            println!(
                "    {}",
                format!("cd {}", result.workspace_path.display()).cyan()
            );
            println!();
            println!(
                "  {} \"{}\"",
                "Suggested prompt:".dimmed(),
                result.suggested_prompt
            );
            println!("  {}", "Or provide your own prompt for the agent.".dimmed());
        }
    }

    Ok(())
}

fn cmd_plan(
    cwd: &Path,
    inline_tasks: Vec<String>,
    file: Option<String>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;
    use std::io::{self, BufRead};

    // Collect tasks from inline args, file, or stdin.
    let tasks: Vec<String> = if !inline_tasks.is_empty() {
        inline_tasks
    } else if let Some(path) = file {
        let content = std::fs::read_to_string(&path)?;
        content
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    } else {
        // Read from stdin.
        let stdin = io::stdin();
        stdin
            .lock()
            .lines()
            .map(|l| l.unwrap_or_default().trim().to_string())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    };

    if tasks.is_empty() {
        eprintln!("error: no tasks provided");
        eprintln!("  usage: writ plan \"Task A\" \"Task B\"");
        eprintln!("  or:    writ plan -f tasks.txt");
        eprintln!("  or:    cat tasks.txt | writ plan");
        std::process::exit(1);
    }

    let repo = Repository::open_from_dir(cwd)?;
    let results = repo.plan(tasks)?;

    match format {
        "json" => {
            let json = serde_json::to_string_pretty(&results)?;
            println!("{json}");
        }
        _ => {
            println!("\n  {} specs created:", results.len().to_string().bold());
            for r in &results {
                println!(
                    "    {}  {}  \"{}\"",
                    r.spec_id.cyan(),
                    r.slug.dimmed(),
                    r.title
                );
            }
            println!();
            println!(
                "  Next: launch your agents. They discover specs via {}.",
                "writ context".cyan()
            );
        }
    }

    Ok(())
}

fn cmd_task_list(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;

    let repo = Repository::open_from_dir(cwd)?;
    let all_specs = repo.list_specs()?;
    let task_specs: Vec<_> = all_specs.iter().filter(|s| s.workspace.is_some()).collect();

    match format {
        "json" => {
            let tasks: Vec<serde_json::Value> = task_specs
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "id": s.id,
                        "title": s.title,
                        "status": format!("{:?}", s.status).to_lowercase(),
                        "workspace": s.workspace,
                        "seal_count": s.sealed_by.len(),
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&tasks)?);
        }
        _ => {
            if task_specs.is_empty() {
                println!("No active tasks.");
                println!();
                println!(
                    "  {} Create one with: {}",
                    "→".dimmed(),
                    "writ task \"description\"".bold()
                );
                return Ok(());
            }

            for spec in &task_specs {
                let status_str = format!("{:?}", spec.status).to_lowercase();
                let seal_count = spec.sealed_by.len();
                let seal_str = if seal_count == 1 {
                    "1 seal".to_string()
                } else {
                    format!("{} seals", seal_count)
                };

                if spec.status == writ_core::spec::SpecStatus::Complete {
                    println!("  {:<24} {}   ({})", spec.id, "complete".green(), seal_str);
                } else {
                    println!("  {:<24} {:<10} {}", spec.id, seal_str, status_str.yellow());
                }
            }

            let task_complete = task_specs
                .iter()
                .filter(|s| s.status == writ_core::spec::SpecStatus::Complete)
                .count();
            let task_in_progress = task_specs.len() - task_complete;
            println!();
            println!(
                "  {} complete / {} in progress",
                task_complete, task_in_progress
            );
        }
    }

    Ok(())
}

/// Open, unclaimed specs that `agent_id` created (finding 87), sorted.
fn unclaimed_specs_created_by(
    repo: &Repository,
    agent_id: &str,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    use writ_core::spec::{LifecycleState, SpecStatus};
    let mut ids: Vec<String> = repo
        .list_specs()?
        .into_iter()
        .filter(|s| {
            s.claimed_by.is_none()
                && s.created_by.as_deref() == Some(agent_id)
                && matches!(s.status, SpecStatus::Pending | SpecStatus::InProgress)
                && !matches!(
                    s.lifecycle_state,
                    LifecycleState::Cancelled
                        | LifecycleState::Completed
                        | LifecycleState::Archived
                )
        })
        .map(|s| s.id)
        .collect();
    ids.sort();
    Ok(ids)
}

/// Injection B (Aubs 2): a seal refused because its spec was committed by
/// a finish prints exactly one command, the follow-up, with this seal's
/// summary and paths filled in; no choice, and no reopen (a human command).
/// Exits 1: nothing was sealed. Returns for every other error.
fn exit_if_committed(repo: &Repository, err: &WritError, summary: &str, paths: Option<&[String]>) {
    let WritError::SpecAlreadyCommitted {
        spec_id,
        title,
        commit_hash,
    } = err
    else {
        return;
    };
    let paths: Vec<String> = match paths {
        Some(p) => p.to_vec(),
        None => committed_spec_pending(repo, spec_id),
    };
    let at = commit_hash
        .as_deref()
        .map(|h| format!(" in {}", &h[..h.len().min(12)]))
        .unwrap_or_default();
    eprintln!(
        "{} spec '{spec_id}' was committed to git{at} by a finish, so a seal on it would never be committed. Nothing was sealed.",
        "ERROR:".red().bold()
    );
    eprintln!("  Seal this work on its follow-up spec; paste this as is:");
    if paths.is_empty() {
        eprintln!(
            "  (no pending files of '{spec_id}' found: put your changed files after --paths)"
        );
    }
    eprintln!();
    eprintln!(
        "    {}",
        writ_core::doctor::committed_followup_command(spec_id, title, summary, &paths)
    );
    process::exit(1);
}

/// Finding 124: `writ spec done` whose spec a finish already committed.
/// Exits 0, names the spec and the commit, records the summary as a
/// post-commit note; never tells the agent to create a spec.
fn spec_done_after_commit(
    repo: &Repository,
    spec: &writ_core::spec::Spec,
    agent_id: &str,
    summary: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let recorded = repo.record_post_commit_note(&spec.id, agent_id, summary)?;
    let at = spec
        .commit_hash
        .as_deref()
        .map(|h| format!(" in {}", &h[..h.len().min(7)]))
        .unwrap_or_default();
    println!(
        "spec '{}' is already committed{at} by a finish; nothing to close.",
        spec.id
    );
    if summary.is_some_and(|s| !s.trim().is_empty()) {
        println!(
            "  your summary is kept on the spec as a post-commit note ({} on record); `writ handoff` shows it.",
            recorded.post_commit_notes.len()
        );
    }
    Ok(())
}

/// Finding 121: the committed spec an auto-scoped seal meant: the newest
/// spec `agent_id` claimed or created that a finish committed, preferring one
/// whose seals touched `paths`. `None` when the agent's newest spec is open.
fn committed_spec_of(
    repo: &Repository,
    agent_id: &str,
    paths: Option<&[String]>,
) -> Option<writ_core::spec::Spec> {
    use writ_core::spec::CommitState;
    let mut mine: Vec<writ_core::spec::Spec> = repo
        .list_specs()
        .ok()?
        .into_iter()
        .filter(|s| {
            s.claimed_by.as_deref() == Some(agent_id) || s.created_by.as_deref() == Some(agent_id)
        })
        .collect();
    mine.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    let committed = |s: &writ_core::spec::Spec| {
        matches!(s.commit_state, CommitState::Committed | CommitState::Pushed)
    };
    if let Some(paths) = paths {
        let touched = mine.iter().find(|s| {
            committed(s)
                && repo.spec_seals(&s.id).is_ok_and(|seals| {
                    seals
                        .iter()
                        .any(|x| x.changes.iter().any(|c| paths.contains(&c.path)))
                })
        });
        if let Some(s) = touched {
            return Some(s.clone());
        }
    }
    mine.into_iter().next().filter(committed)
}

/// Pending files the committed spec sealed or scoped: the paths a seal
/// without `--paths` meant.
fn committed_spec_pending(repo: &Repository, spec_id: &str) -> Vec<String> {
    let Ok(state) = repo.state() else {
        return Vec::new();
    };
    let scope = repo
        .load_spec(spec_id)
        .map(|s| s.file_scope)
        .unwrap_or_default();
    let sealed: std::collections::HashSet<String> = repo
        .spec_seals(spec_id)
        .unwrap_or_default()
        .iter()
        .flat_map(|s| s.changes.iter().map(|c| c.path.clone()))
        .collect();
    let mut out: Vec<String> = state
        .changes
        .iter()
        .map(|f| f.path.clone())
        .filter(|p| {
            sealed.contains(p)
                || scope
                    .iter()
                    .any(|e| e == p || (e.ends_with('/') && p.starts_with(e.as_str())))
        })
        .collect();
    out.sort();
    out
}

#[allow(clippy::too_many_arguments)]
fn cmd_seal(
    cwd: &Path,
    summary: &str,
    agent_id: &str,
    explicit_agent: bool,
    spec_id: Option<String>,
    status: &str,
    paths: Option<Vec<String>>,
    tests_passed: Option<u32>,
    tests_failed: Option<u32>,
    linted: bool,
    allow_empty: bool,
    expected_head: Option<String>,
    enforce_scope: bool,
    force: bool,
    allow_removals: Vec<String>,
    advisories: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let is_agent = detect_agent_from_env().is_some();

    let mut repo = Repository::open_from_dir(cwd)?;
    repo.enable_survival_checks();
    // The flag can only turn enforcement on; `[security] scope_enforcement`
    // in config.toml is honoured when the flag is absent (finding 35).
    if enforce_scope {
        repo.set_enforce_scope(true);
    }
    repo.set_allow_own_line_removal(force);
    repo.set_allow_removal_paths(allow_removals);

    // SK.3b: Auto-scope spec for agents. If --spec is omitted, try to find
    // the agent's single claimed in-progress spec. Falls back to C.13
    // enforcement if auto-scoping fails.
    let spec_id = if let Some(ref input) = spec_id {
        // Explicit --spec provided — resolve via slug/prefix.
        let spec = repo.resolve_spec(input)?;
        Some(spec.id.clone())
    } else {
        // Try auto-scoping from agent's claimed spec.
        match repo.resolve_spec_for_agent(None, agent_id) {
            Ok(id) => Some(id),
            Err(_) => {
                // Finding 85: several claims is not "no spec"; name them.
                let held: Vec<String> = repo
                    .list_specs()?
                    .into_iter()
                    .filter(|s| {
                        s.claimed_by.as_deref() == Some(agent_id)
                            && s.status != writ_core::spec::SpecStatus::Complete
                            && !matches!(
                                s.lifecycle_state,
                                writ_core::spec::LifecycleState::Cancelled
                                    | writ_core::spec::LifecycleState::Completed
                                    | writ_core::spec::LifecycleState::Archived
                            )
                    })
                    .map(|s| s.id)
                    .collect();
                if held.len() > 1 {
                    eprintln!(
                        "{} You hold {} claimed specs ({}); pass --spec <id>. Nothing was sealed.",
                        "ERROR:".red().bold(),
                        held.len(),
                        held.join(", ")
                    );
                    process::exit(1);
                }
                // Finding 87: the agent's own single unclaimed open spec
                // is claimed by its first seal; several: name them.
                let created = unclaimed_specs_created_by(&repo, agent_id)?;
                if created.len() == 1 {
                    repo.spec_claim(&created[0], agent_id)?;
                    eprintln!(
                        "{} claimed spec {} (you created it) for this seal",
                        "note:".cyan().bold(),
                        created[0]
                    );
                    Some(created[0].clone())
                } else if created.len() > 1 {
                    eprintln!(
                        "{} You created {} unclaimed specs ({}); pass --spec <id>. Nothing was sealed.",
                        "ERROR:".red().bold(),
                        created.len(),
                        created.join(", ")
                    );
                    process::exit(1);
                // C.13 (findings 98 to 100): no auto-scope available.
                } else {
                    // Finding 121: the agent's newest spec was committed by a
                    // finish; say so with the one follow up command.
                    if let Some(c) = committed_spec_of(&repo, agent_id, paths.as_deref()) {
                        let err = WritError::SpecAlreadyCommitted {
                            spec_id: c.id.clone(),
                            title: c.title.clone(),
                            commit_hash: c.commit_hash.clone(),
                        };
                        exit_if_committed(&repo, &err, summary, paths.as_deref());
                    }
                    use writ_core::repo::{no_spec_seal_policy, NoSpecSeal, NO_SPEC_FIX};
                    let strict = repo.claims_strict();
                    match no_spec_seal_policy(is_agent, explicit_agent, strict) {
                        NoSpecSeal::Refuse => {
                            eprintln!(
                                "{} No active spec for this seal. Nothing was sealed.",
                                "ERROR:".red().bold()
                            );
                            eprintln!("  Create and claim one: {NO_SPEC_FIX}");
                            eprintln!("  Then retry your seal.");
                            eprintln!();
                            if strict && !is_agent && !explicit_agent {
                                eprintln!("  [security] claim_enforcement = \"strict\" requires every seal to have a spec.");
                            } else {
                                eprintln!("  Agents must link seals to specs for tracking and coordination.");
                            }
                            process::exit(1);
                        }
                        NoSpecSeal::Warn => {
                            eprintln!(
                                "{} This seal has no spec. For tracking, create and claim one: {NO_SPEC_FIX}",
                                "warning:".yellow().bold()
                            );
                            None
                        }
                    }
                }
            }
        }
    };

    // C.14: Context token check — warn if writ context wasn't run recently.
    // After spec resolution, so a refused seal prints one message only.
    if advisories && is_agent && !check_context_token(cwd) {
        eprintln!(
            "{} No `writ context` run detected this session.",
            "warning:".yellow().bold()
        );
        eprintln!("  Run `writ context` first to get project state; your work may conflict with other agents.");
    }

    let agent = AgentIdentity {
        id: agent_id.to_string(),
        agent_type: if agent_id == "human" {
            AgentType::Human
        } else {
            AgentType::Agent
        },
    };

    let task_status = match status {
        "in-progress" => TaskStatus::InProgress,
        "blocked" => TaskStatus::Blocked,
        "complete" => TaskStatus::Complete,
        other => {
            eprintln!("WARNING: unknown status '{other}', using 'in-progress'");
            TaskStatus::InProgress
        }
    };

    let verification = Verification {
        tests_passed,
        tests_failed,
        linted,
    };

    let mut left_out_scope: Option<SealScope> = None;
    let named_paths = paths.clone();
    // Finding 310: each named path's newest spec seal before this one, to
    // name the source of a reattribution.
    let sources: Vec<(String, writ_core::repo::PathSeal)> = named_paths
        .iter()
        .flatten()
        .filter_map(|p| repo.newest_spec_seal_of(p).map(|n| (p.clone(), n)))
        .collect();
    let spec_named = spec_id.clone();
    // Finding 327: for each named path, the newest seal that holds its
    // content on disk now (with or without a spec), named by a
    // reattribution line; never a spec seal with other bytes.
    let holders: Vec<(String, String, Option<String>)> = named_paths
        .iter()
        .flatten()
        .filter_map(|p| {
            let bytes = std::fs::read(cwd.join(p)).ok()?;
            let hash = writ_core::hash::hash_bytes(&bytes);
            repo.newest_seal_holding(p, &hash)
                .map(|(seal, spec)| (p.clone(), seal, spec))
        })
        .collect();
    let refused = |e: WritError| -> Box<dyn std::error::Error> {
        exit_if_committed(&repo, &e, summary, named_paths.as_deref());
        e.into()
    };
    let (seal, conflict_warning) = if let Some(paths) = paths {
        match repo.seal_paths_reattributing(
            agent,
            summary.to_string(),
            spec_id,
            task_status,
            verification,
            &paths,
            allow_empty,
        ) {
            Ok(s) => (s, None),
            // Finding 114: a doctor seal fix run a second time (by the same
            // agent, or seconds after another) finds nothing left to seal.
            // The state is clear, so this is success, said plainly.
            // A path that is not on disk (a typo, or a deletion) keeps the
            // error: only files that exist and have no unsealed change are
            // "already clear".
            Err(WritError::NothingToSeal) if paths.iter().all(|p| cwd.join(p).is_file()) => {
                // Finding 310: with --spec, clear only when each path's
                // newest seal is already on that spec (finding 114).
                let clear = spec_named.as_deref().is_none_or(|sid| {
                    paths
                        .iter()
                        .all(|p| sources.iter().any(|(sp, n)| sp == p && n.spec_id == sid))
                });
                if !clear {
                    eprintln!(
                        "nothing to seal: none of {} has unsealed changes, and no other spec's newest seal holds them; nothing was sealed under {}",
                        paths.join(", "),
                        spec_named.as_deref().unwrap_or_default()
                    );
                    process::exit(1);
                }
                println!(
                    "nothing to seal: none of {} has unsealed changes; the state is already clear",
                    paths.join(", ")
                );
                return Ok(());
            }
            Err(e) => return Err(refused(e)),
        }
    } else if expected_head.is_some() {
        match repo.seal_with_check_scoped(
            agent,
            summary.to_string(),
            spec_id,
            task_status,
            verification,
            allow_empty,
            expected_head,
        ) {
            Ok((s, warning, scope)) => {
                left_out_scope = scope;
                (s, warning)
            }
            Err(WritError::NothingInScope { spec_id, scope }) => {
                print_nothing_in_scope(&spec_id, &scope, summary, agent_id, false);
                process::exit(1);
            }
            Err(e) => return Err(refused(e)),
        }
    } else {
        let result = repo.seal_scoped(
            agent,
            summary.to_string(),
            spec_id,
            task_status,
            verification,
            allow_empty,
            ScopeMode::Seal,
        );
        match result {
            Ok((s, scope)) => {
                left_out_scope = scope;
                (s, None)
            }
            Err(WritError::NothingInScope { spec_id, scope }) => {
                print_nothing_in_scope(&spec_id, &scope, summary, agent_id, false);
                process::exit(1);
            }
            Err(e) => return Err(refused(e)),
        }
    };

    let spec_slug_display = seal
        .spec_id
        .as_deref()
        .and_then(|sid| repo.load_spec(sid).ok())
        .filter(|s| !s.slug.is_empty())
        .map(|s| format!("  spec: {} ({})", s.id.cyan(), s.slug.dimmed()))
        .or_else(|| {
            seal.spec_id
                .as_deref()
                .map(|sid| format!("  spec: {}", sid.cyan()))
        })
        .unwrap_or_default();
    println!(
        "{} {}{}",
        "sealed".green().bold(),
        seal.id[..12].cyan(),
        spec_slug_display
    );
    // Finding 310: a reattribution says where the content came from.
    if let Some(sid) = seal.spec_id.as_deref() {
        for c in seal.changes.iter().filter(|c| c.old_hash == c.new_hash) {
            let Some((_, holder, spec)) = holders
                .iter()
                .find(|(p, h, spec)| *p == c.path && *h != seal.id && spec.as_deref() != Some(sid))
            else {
                continue;
            };
            let whose = match spec {
                Some(s) => format!("spec {s}"),
                None => "no spec".to_string(),
            };
            println!(
                "  sealed {} under {sid}: same content as seal {} ({whose}) for {}",
                &seal.id[..12],
                &holder[..holder.len().min(12)],
                c.path
            );
        }
    }
    // Finding 102: an override is stated, with who else worked on the file.
    for ctx in &seal.override_context {
        println!(
            "  {} {}",
            "override:".yellow(),
            ctx.describe(&seal.agent.id, &seal.id)
        );
    }

    if let Some(ref w) = conflict_warning {
        if w.is_clean {
            println!(
                "  {} HEAD moved ({} intervening seal(s)), but no file overlap",
                "note:".dimmed(),
                w.intervening_seals.len()
            );
        } else {
            println!(
                "  {} HEAD moved, {} overlapping file(s):",
                "WARNING:".yellow().bold(),
                w.overlapping_files.len()
            );
            for f in &w.overlapping_files {
                println!("    {} {}", "!".yellow(), f.red());
            }
            println!(
                "  consider running {} to reconcile",
                "`writ converge`".cyan()
            );
        }
    }
    println!("  {} {}", "summary:".dimmed(), seal.summary);
    if seal.verification.tests_passed.is_some()
        || seal.verification.tests_failed.is_some()
        || seal.verification.linted
    {
        print!("  {}:", "verified".dimmed());
        if let Some(p) = seal.verification.tests_passed {
            print!(" {} passed", p.to_string().green());
        }
        if let Some(f) = seal.verification.tests_failed {
            print!(" {} failed", f.to_string().red());
        }
        if seal.verification.linted {
            print!(" {}", "linted".green());
        }
        println!();
    }
    println!("  {} {} file(s)", "changes:".dimmed(), seal.changes.len());
    for c in &seal.changes {
        let marker = match c.change_type {
            ChangeType::Added => "+".green(),
            ChangeType::Modified => "~".yellow(),
            ChangeType::Deleted => "-".red(),
        };
        println!("    {marker} {}", c.path);
    }

    // Seal warnings not shown elsewhere (FILE_SCOPE prints as SCOPE below,
    // GHOST_WORK as a HINT): CLAIM, SHARED, AGENT_SCOPE, CHAIN_BREAK, ...
    for w in seal
        .warnings
        .iter()
        .filter(|w| !w.starts_with("FILE_SCOPE:") && !w.starts_with("GHOST_WORK:"))
    {
        println!("  {} {}", "warning:".yellow().bold(), w);
    }

    if let (Some(scope), Some(sid)) = (&left_out_scope, seal.spec_id.as_deref()) {
        print_left_out(scope, sid, summary, agent_id, false);
    }

    // Show seal-triggered convergence result if convergence was attempted.
    if let Some(ref conv) = seal.convergence {
        if conv.attempted {
            if conv.succeeded {
                println!(
                    "  {} merged {} file(s) across {} specs",
                    "converged:".green().bold(),
                    conv.files_merged,
                    conv.specs_involved.len()
                );
            } else {
                println!(
                    "  {} {}",
                    "convergence:".yellow().bold(),
                    conv.message.as_deref().unwrap_or("incomplete")
                );
            }
        }
    }

    if seal.changes.is_empty() && !seal.summary.is_empty() && !allow_empty {
        println!(
            "  {} 0 file changes but summary is non-empty.",
            "HINT:".yellow().bold()
        );
        println!("        Another agent may have sealed overlapping files first.");
        println!(
            "        Check {} for file ownership.",
            "`writ context`".cyan()
        );
    }

    if let Some(ref sid) = seal.spec_id {
        let changed: Vec<String> = seal.changes.iter().map(|c| c.path.clone()).collect();
        if let Some(w) = repo.check_file_scope(sid, &changed) {
            println!(
                "  {} {} file(s) outside spec '{}' scope:",
                "SCOPE:".yellow().bold(),
                w.out_of_scope_files.len(),
                w.spec_id.cyan()
            );
            for f in &w.out_of_scope_files {
                println!("    {} {}", "!".yellow(), f.red());
            }
        }

        if seal.status == TaskStatus::Complete {
            let prior_seals = repo.spec_seals(sid).unwrap_or_default();
            let has_in_progress = prior_seals
                .iter()
                .any(|s| s.id != seal.id && s.status == TaskStatus::InProgress);
            if !has_in_progress && prior_seals.len() <= 1 {
                eprintln!(
                    "  {} This is the only seal for spec '{}' and it's marked 'complete'.",
                    "HINT:".yellow().bold(),
                    sid.cyan()
                );
                eprintln!("        Consider using --status in-progress for intermediate work,");
                eprintln!("        reserving --status complete for the final checkpoint.");
            }
        }
    }

    Ok(())
}

/// Print each file a default-scope seal left out, why, and paste-ready
/// commands to seal them explicitly (S.1). Agents read stdout and retry.
fn print_left_out(scope: &SealScope, spec_id: &str, summary: &str, agent_id: &str, done: bool) {
    if !scope.has_left_out() {
        return;
    }
    let count = scope.other_specs.len() + scope.unowned.len();
    println!(
        "  {} {} pending file(s) not in this seal:",
        "left out:".yellow().bold(),
        count
    );
    for line in scope.left_out_lines() {
        println!("    {} {}", "·".yellow(), line);
    }
    if let Some(line) = scope.retry_line(summary, spec_id, agent_id, done) {
        if scope.retry_needs_paths() {
            println!(
                "  Another agent is working here, so writ cannot tell which of these are yours."
            );
            println!(
                "  Replace {} with the files YOU changed (comma-separated) and run:",
                seal_scope::PATHS_PLACEHOLDER
            );
        } else {
            println!("  If you changed these files, seal them with:");
        }
        println!("    {line}");
    }
    if !scope.other_specs.is_empty() {
        println!(
            "  Files owned by another spec are left for it. If you edited one too, add it to --paths; it becomes shared."
        );
    }
}

/// Explain a seal that found nothing in its default scope, on stdout.
fn print_nothing_in_scope(
    spec_id: &str,
    scope: &SealScope,
    summary: &str,
    agent_id: &str,
    done: bool,
) {
    println!(
        "{} nothing sealed for spec {}: every pending file is outside its default scope.",
        "NOT SEALED:".yellow().bold(),
        spec_id.cyan()
    );
    print_left_out(scope, spec_id, summary, agent_id, done);
}

/// Finding 262: one stderr line per kind of seal `writ log --all` could
/// not read: removed by `gc run --committed` (recorded in
/// `.writ/gc-log.jsonl`), or gone with no gc record.
fn print_missing_seals_note(repo: &Repository, missing: &[String]) {
    if missing.is_empty() {
        return;
    }
    let gc = writ_core::convergence::survival::gc_archived_ids(repo);
    let known = missing.iter().filter(|id| gc.contains(id.as_str())).count();
    if known > 0 {
        eprintln!(
            "note: {known} seal(s) the history names were removed by `writ gc run --committed` (recorded in .writ/gc-log.jsonl); listing the seals that remain"
        );
    }
    if missing.len() > known {
        eprintln!(
            "note: {} seal(s) the history names are not in the store and gc recorded no removal; listing the seals that remain",
            missing.len() - known
        );
    }
}

/// Sprint 12 item 2 slice 2 (4): a seal's worktree record, readable, for
/// `writ show` and `writ log --all`: where a worktree seal was made, and
/// what a converge seal joined. Empty for any other seal.
fn worktree_seal_lines(seal: &writ_core::seal::Seal) -> Vec<(&'static str, String)> {
    let short = |s: &str| s[..12.min(s.len())].to_string();
    let branch = |b: &Option<String>| {
        b.as_deref()
            .map(|b| format!(" (branch {b})"))
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    if let Some(o) = &seal.origin {
        out.push((
            "made in",
            format!(
                "worktree {}{} at commit {}",
                o.worktree,
                branch(&o.branch),
                short(&o.head_commit)
            ),
        ));
    }
    if let Some(c) = &seal.converged_from {
        let into = c
            .left_seal
            .as_deref()
            .map(|l| format!(" into main seal {}", short(l)))
            .unwrap_or_default();
        out.push((
            "converged",
            format!(
                "worktree {}{}, base {}, from seal {}{into}",
                c.worktree,
                branch(&c.branch),
                short(&c.base_commit),
                short(&c.right_seal)
            ),
        ));
    }
    out
}

fn cmd_log(
    cwd: &Path,
    format: &str,
    limit: Option<usize>,
    spec: Option<String>,
    all: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let mut seals = match (&spec, all) {
        (Some(spec_id), _) => repo.spec_seals(spec_id)?,
        (None, true) => {
            // Finding 262: seals the history names that the store no longer
            // holds are a note on stderr, never an error.
            let (seals, missing) = repo.log_all_with_worktrees()?;
            print_missing_seals_note(&repo, &missing);
            seals
        }
        (None, false) => repo.log()?,
    };

    if let Some(n) = limit {
        seals.truncate(n);
    }

    match format {
        fmt @ ("json" | "json-compact") => {
            if let Some(formatter) = make_formatter(fmt, cwd) {
                println!("{}", formatter.format_seal_log(&seals)?);
            }
        }
        "brief" => {
            use writ_core::auto_seal::{collapse, run_summary, LogItem};
            for item in collapse(&seals) {
                let seal = match item {
                    LogItem::One(s) => s,
                    LogItem::AutoRun(run) => {
                        println!(
                            "{}..{} {} {} spec:{}",
                            &run[0].id[..12],
                            &run[run.len() - 1].id[..12],
                            run[0].agent.id,
                            run_summary(&run),
                            run[0].spec_id.as_deref().unwrap_or("-")
                        );
                        continue;
                    }
                };
                let spec_part = seal
                    .spec_id
                    .as_deref()
                    .map(|s| {
                        let slug = repo
                            .load_spec(s)
                            .ok()
                            .filter(|sp| !sp.slug.is_empty())
                            .map(|sp| sp.slug.clone())
                            .unwrap_or_default();
                        if slug.is_empty() {
                            format!(" spec:{s}")
                        } else {
                            format!(" spec:{s} ({slug})")
                        }
                    })
                    .unwrap_or_default();
                println!(
                    "{} {} {}{}",
                    &seal.id[..12],
                    seal.agent.id,
                    seal.summary,
                    spec_part
                );
            }
        }
        _ => {
            if seals.is_empty() {
                println!("{}", "no seals yet".dimmed());
                return Ok(());
            }

            use writ_core::auto_seal::{collapse, run_summary, LogItem};
            for (i, item) in collapse(&seals).into_iter().enumerate() {
                if i > 0 {
                    println!();
                }
                let seal = match item {
                    LogItem::One(s) => s,
                    LogItem::AutoRun(run) => {
                        print_auto_run(&repo, &run, run_summary(&run));
                        continue;
                    }
                };
                println!("{} {}", "seal".yellow(), seal.id[..12].yellow().bold());
                println!("  agent:   {}", seal.agent.id.cyan());
                println!(
                    "  time:    {}",
                    seal.timestamp
                        .format("%Y-%m-%d %H:%M:%S UTC")
                        .to_string()
                        .dimmed()
                );
                let spec = seal
                    .spec_id
                    .as_deref()
                    .and_then(|id| repo.load_spec(id).ok());
                if let Some(ref spec_id) = seal.spec_id {
                    // Show the slug alongside the ID when the spec loads.
                    let slug_part = spec
                        .as_ref()
                        .filter(|s| !s.slug.is_empty())
                        .map(|s| format!("  {}", s.slug))
                        .unwrap_or_default();
                    println!("  spec:    {}{}", spec_id.cyan(), slug_part.dimmed());
                }
                let status_str = format!("{:?}", seal.status);
                let colored_status = match seal.status {
                    TaskStatus::Complete => status_str.green(),
                    TaskStatus::Blocked => status_str.red(),
                    TaskStatus::InProgress => status_str.yellow(),
                };
                println!(
                    "  status:  {colored_status}{}",
                    seal_status_note(&seal.status, spec.as_ref()).dimmed()
                );
                for (label, value) in worktree_seal_lines(&seal) {
                    println!("  {:<8} {value}", format!("{label}:"));
                }
                println!("  summary: {}", seal.summary);
                println!("  changes: {} file(s)", seal.changes.len());
                if !seal.warnings.is_empty() {
                    for w in &seal.warnings {
                        println!("  {}", format!("WARNING: {w}").yellow());
                    }
                }
            }
        }
    }

    print_diverged_branch_warnings(&repo);

    Ok(())
}

/// Text log block for a run of consecutive auto seals (sprint 6): one
/// block, one summary line with the count and span; `--format json` keeps
/// every seal.
fn print_auto_run(repo: &Repository, run: &[&writ_core::seal::Seal], summary: String) {
    let (newest, oldest) = (run[0], run[run.len() - 1]);
    println!(
        "{} {}..{}",
        "seals".yellow(),
        newest.id[..12].yellow().bold(),
        oldest.id[..12].yellow()
    );
    println!("  agent:   {}", newest.agent.id.cyan());
    println!(
        "  time:    {}",
        format!(
            "{} .. {}",
            oldest.timestamp.format("%Y-%m-%d %H:%M:%S"),
            newest.timestamp.format("%H:%M:%S UTC")
        )
        .dimmed()
    );
    if let Some(ref spec_id) = newest.spec_id {
        let slug_part = repo
            .load_spec(spec_id)
            .ok()
            .filter(|s| !s.slug.is_empty())
            .map(|s| format!("  {}", s.slug))
            .unwrap_or_default();
        println!("  spec:    {}{}", spec_id.cyan(), slug_part.dimmed());
    }
    println!("  summary: {summary}");
}

fn print_diverged_branch_warnings(repo: &Repository) {
    if let Ok(diverged) = repo.diverged_branches() {
        if !diverged.is_empty() {
            let total_seals: usize = diverged.iter().map(|b| b.seal_count).sum();
            eprintln!();
            eprintln!(
                "  {} {} diverged branch(es) with {} seal(s) not reachable from HEAD:",
                "WARNING:".yellow().bold(),
                diverged.len(),
                total_seals,
            );
            for b in &diverged {
                eprintln!(
                    "    branch '{}': {} seal(s) by {} (tip: {})",
                    b.spec_id.cyan(),
                    b.seal_count,
                    b.agents.join(", ").cyan(),
                    &b.tip_seal[..12.min(b.tip_seal.len())],
                );
            }
            eprintln!(
                "  Run {} to merge, or {} to inspect.",
                "'writ converge'".cyan(),
                "'writ log --spec <id>'".cyan()
            );
            eprintln!();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_diff(
    cwd: &Path,
    from: Option<String>,
    to: Option<String>,
    format: &str,
    spec_filter: Option<String>,
    agent_filter: Option<String>,
    completed: bool,
    all: bool,
    file_filter: Option<String>,
    stat: bool,
    name_only: bool,
    cached: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let mut diff_output = match (&from, &to) {
        (Some(f), Some(t)) => repo.diff_seals(f, t)?,
        (None, None) => repo.diff()?,
        _ => {
            return Err("must provide both --from and --to, or neither".into());
        }
    };

    // --cached: filter to files from completed-but-uncommitted specs.
    // This shows what `writ finish` would commit.
    let effective_completed = completed || cached;

    // Build a set of allowed file paths based on filtering flags.
    let has_filter = spec_filter.is_some()
        || agent_filter.is_some()
        || effective_completed
        || file_filter.is_some();

    if has_filter {
        let allowed_paths: std::collections::HashSet<String> = if let Some(ref path) = file_filter {
            // Single file filter — just that path.
            std::iter::once(path.clone()).collect()
        } else {
            // Collect file paths from seals matching the filter criteria.
            collect_filtered_paths(
                &repo,
                spec_filter.as_deref(),
                agent_filter.as_deref(),
                effective_completed,
                all,
            )?
        };

        diff_output
            .files
            .retain(|f| allowed_paths.contains(&f.path));

        // Recompute totals after filtering.
        diff_output.files_changed = diff_output.files.len();
        diff_output.total_additions = diff_output.files.iter().map(|f| f.additions).sum();
        diff_output.total_deletions = diff_output.files.iter().map(|f| f.deletions).sum();

        // Update description with filter info.
        if let Some(ref id) = spec_filter {
            diff_output.description = format!("{} (spec: {})", diff_output.description, id);
        }
        if let Some(ref name) = agent_filter {
            diff_output.description = format!("{} (agent: {})", diff_output.description, name);
        }
    }

    // Use name-only or stat mode if requested.
    let effective_format = if name_only {
        "name-only"
    } else if stat {
        "stat"
    } else {
        format
    };

    match effective_format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&diff_output)?);
        }
        "json-compact" => {
            println!("{}", serde_json::to_string(&diff_output)?);
        }
        "name-only" => {
            if diff_output.files.is_empty() {
                println!("no changes");
            } else {
                for f in &diff_output.files {
                    println!("{}", f.path);
                }
            }
        }
        "stat" | "brief" => {
            if diff_output.files.is_empty() {
                println!("no changes");
            } else {
                for f in &diff_output.files {
                    let marker = match f.change_type {
                        ChangeType::Added => "+",
                        ChangeType::Modified => "~",
                        ChangeType::Deleted => "-",
                    };
                    println!("  {marker} {} (+{}, -{})", f.path, f.additions, f.deletions);
                }
                println!(
                    "\n{} file(s) changed, {} addition(s), {} deletion(s)",
                    diff_output.files_changed,
                    diff_output.total_additions,
                    diff_output.total_deletions,
                );
            }
        }
        _ => {
            // Human-readable unified diff format
            if diff_output.files.is_empty() {
                println!("{}", "no changes".dimmed());
            } else {
                for file_diff in &diff_output.files {
                    if file_diff.is_binary {
                        println!(
                            "{}",
                            format!("Binary file {} differs", file_diff.path).dimmed()
                        );
                        continue;
                    }

                    println!("{}", format!("--- a/{}", file_diff.path).bold());
                    println!("{}", format!("+++ b/{}", file_diff.path).bold());

                    for hunk in &file_diff.hunks {
                        println!(
                            "{}",
                            format!(
                                "@@ -{},{} +{},{} @@",
                                hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
                            )
                            .cyan()
                        );
                        for line in &hunk.lines {
                            match line.op {
                                LineOp::Add => {
                                    println!("{}", format!("+{}", line.content).green());
                                }
                                LineOp::Remove => {
                                    println!("{}", format!("-{}", line.content).red());
                                }
                                LineOp::Context => {
                                    println!(" {}", line.content);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

/// Collect file paths from seals matching the given filter criteria.
/// Used by cmd_diff to filter diff output by spec, agent, or completion status.
fn collect_filtered_paths(
    repo: &Repository,
    spec_filter: Option<&str>,
    agent_filter: Option<&str>,
    completed_only: bool,
    include_all: bool,
) -> Result<std::collections::HashSet<String>, Box<dyn std::error::Error>> {
    use writ_core::spec::SpecStatus;

    let mut paths = std::collections::HashSet::new();

    if let Some(spec_id) = spec_filter {
        // Get all seals for this specific spec.
        if let Ok(seals) = repo.spec_seals(spec_id) {
            for seal in &seals {
                for change in &seal.changes {
                    paths.insert(change.path.clone());
                }
            }
        }
        return Ok(paths);
    }

    if agent_filter.is_some() || completed_only {
        // Get all seals across all branches.
        let seals = repo.log_all()?;

        // Build set of completed spec IDs for filtering.
        let completed_specs: std::collections::HashSet<String> = if completed_only && !include_all {
            repo.list_specs()?
                .iter()
                .filter(|s| s.status == SpecStatus::Complete)
                .map(|s| s.id.clone())
                .collect()
        } else {
            std::collections::HashSet::new()
        };

        for seal in &seals {
            // Agent filter: skip seals from other agents.
            if let Some(agent_name) = agent_filter {
                if seal.agent.id != agent_name {
                    continue;
                }
            }

            // Completed filter: skip seals not linked to completed specs.
            if completed_only && !include_all {
                match &seal.spec_id {
                    Some(sid) if completed_specs.contains(sid) => {}
                    _ => continue,
                }
            }

            for change in &seal.changes {
                paths.insert(change.path.clone());
            }
        }
    }

    Ok(paths)
}

#[allow(clippy::too_many_arguments)]
fn cmd_context(
    cwd: &Path,
    spec: Option<String>,
    for_agent: Option<String>,
    seal_limit: usize,
    status: Option<String>,
    agent: Option<String>,
    format: &str,
    limits: &ContextLimits,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let scope = if let Some(id) = spec {
        ContextScope::Spec(id)
    } else if let Some(id) = for_agent {
        ContextScope::Agent(id)
    } else {
        ContextScope::Full
    };

    let filter_status = match status.as_deref() {
        Some("in-progress") => Some(TaskStatus::InProgress),
        Some("complete") => Some(TaskStatus::Complete),
        Some("blocked") => Some(TaskStatus::Blocked),
        Some(other) => {
            return Err(format!(
                "unknown status filter: '{other}' (use in-progress, complete, or blocked)"
            )
            .into());
        }
        None => None,
    };

    // Auto-set workspace filter when repo is in a non-main workspace
    let ws = if repo.active_workspace() != "main" {
        Some(repo.active_workspace().to_string())
    } else {
        None
    };

    let filter = ContextFilter {
        status: filter_status,
        agent,
        workspace: ws,
    };

    // Budget is measured in the format being printed; formats without a
    // serializer (human, brief) are measured as compact JSON.
    let measure_with = make_formatter(format, cwd);
    let measure = |c: &writ_core::context::ContextOutput| -> writ_core::WritResult<usize> {
        match &measure_with {
            Some(f) => Ok(f.format_context(c)?.len()),
            None => Ok(serde_json::to_string(c)?.len()),
        }
    };
    let ctx = repo.context_limited(scope, seal_limit, &filter, limits, measure)?;

    match format {
        "brief" => {
            let project_name = resolve_project_name(cwd);
            println!(
                "{}",
                format::format_brief_context(&ctx, project_name.as_deref())?
            );
        }
        "human" => {
            // ── Header ──────────────────────────────────────────────────
            let project_name = ctx
                .workspace
                .as_deref()
                .filter(|w| *w != "main")
                .unwrap_or("project");
            let spec_count = ctx.all_specs.as_ref().map(|s| s.len()).unwrap_or(0);
            println!();
            print!(
                "  {} {}",
                "writ context".green().bold(),
                format!("| {} | {} tracked", project_name, ctx.tracked_files).dimmed(),
            );
            if spec_count > 0 {
                print!(
                    " | {} spec{}",
                    spec_count,
                    if spec_count == 1 { "" } else { "s" }
                );
            }
            println!();

            // ── Doctor (finding 86) ─────────────────────────────────────
            if let Some(ref d) = ctx.doctor {
                println!("  {} {}", "doctor:".cyan(), d.headline);
                for f in &d.findings {
                    let fix = f
                        .fix_command
                        .as_deref()
                        .unwrap_or("none to paste; needs your decision");
                    println!("    [{}] {}: {}", f.severity.as_str(), f.check, f.message);
                    println!("      fix: {fix}");
                    println!("      who: {}", f.who_may_fix());
                }
            }

            // ── Session complete banner ─────────────────────────────────
            if let Some(ref ss) = ctx.session_summary {
                println!();
                println!("  {} {}", "SESSION COMPLETE".green().bold(), ss.headline,);
                println!("  {} file(s) changed. {}", ss.files_changed, ss.message);
            }

            // ── Active spec (spec-scoped view) ─────────────────────────
            if let Some(ref spec) = ctx.active_spec {
                println!();
                let slug_part = if !spec.slug.is_empty() {
                    format!("  {}", spec.slug.dimmed())
                } else {
                    String::new()
                };
                println!(
                    "  {} {}{} {}",
                    "spec:".bold(),
                    spec.id.cyan(),
                    slug_part,
                    format!("({})", format!("{:?}", spec.status).to_lowercase()).dimmed(),
                );
                if !spec.title.is_empty() {
                    println!("        {}", spec.title);
                }
            }

            // ── Specs table ─────────────────────────────────────────────
            if let Some(ref specs) = ctx.all_specs {
                if !specs.is_empty() && ctx.active_spec.is_none() {
                    println!();
                    println!("  {}", "Specs".bold(),);
                    println!("  {}", "─".repeat(60).dimmed(),);
                    for spec in specs {
                        let status_str = format!("{:?}", spec.status).to_lowercase();
                        let colored_status = match spec.status {
                            writ_core::spec::SpecStatus::Complete => status_str.green(),
                            writ_core::spec::SpecStatus::Blocked => status_str.red(),
                            writ_core::spec::SpecStatus::InProgress => status_str.yellow(),
                            writ_core::spec::SpecStatus::Pending => status_str.dimmed(),
                        };
                        let claimed = spec.claimed_by.as_deref().unwrap_or("unclaimed");
                        let seal_count = spec.sealed_by.len();
                        let seal_info = if seal_count > 0 {
                            format!(
                                "{} seal{}",
                                seal_count,
                                if seal_count == 1 { "" } else { "s" }
                            )
                        } else {
                            String::new()
                        };
                        let id_slug = if !spec.slug.is_empty() {
                            format!("{} {}", spec.id, spec.slug)
                        } else {
                            spec.id.clone()
                        };
                        println!(
                            "  {:<30} {:<14} {:<16} {}",
                            id_slug.cyan(),
                            colored_status,
                            claimed.dimmed(),
                            seal_info.dimmed(),
                        );
                    }
                }
            }

            // ── Unclaimed specs ─────────────────────────────────────────
            if !ctx.unclaimed_specs.is_empty() {
                println!();
                println!(
                    "  {} {}",
                    "Unclaimed".bold(),
                    format!("({} available)", ctx.unclaimed_specs.len()).dimmed(),
                );
                for us in &ctx.unclaimed_specs {
                    println!("    {} {}", us.id.cyan(), us.title.dimmed(),);
                }
            }

            // ── Working state ───────────────────────────────────────────
            println!();
            if ctx.working_state.clean {
                println!("  {} {}", "Working state:".bold(), "clean".green(),);
            } else {
                let new_count = ctx.working_state.new_files.len();
                let mod_count = ctx.working_state.modified_files.len();
                let del_count = ctx.working_state.deleted_files.len();
                let mut parts = Vec::new();
                if new_count > 0 {
                    parts.push(format!("+{new_count} new").green().to_string());
                }
                if mod_count > 0 {
                    parts.push(format!("~{mod_count} modified").yellow().to_string());
                }
                if del_count > 0 {
                    parts.push(format!("-{del_count} deleted").red().to_string());
                }
                println!("  {} {}", "Working state:".bold(), parts.join(", "),);
            }

            // ── Pending changes summary ─────────────────────────────────
            if let Some(ref pc) = ctx.pending_changes {
                if pc.files_changed > 0 {
                    println!(
                        "  {} {} file(s) changed ({}, {})",
                        "Pending:".bold(),
                        pc.files_changed,
                        format!("+{}", pc.total_additions).green(),
                        format!("-{}", pc.total_deletions).red(),
                    );
                }
            }

            // ── Seal nudge ──────────────────────────────────────────────
            if let Some(ref nudge) = ctx.seal_nudge {
                println!("  {} {}", "Nudge:".yellow().bold(), nudge.message,);
            }

            // ── Recent seals ────────────────────────────────────────────
            if !ctx.recent_seals.is_empty() {
                println!();
                println!("  {}", "Recent Seals".bold(),);
                println!("  {}", "─".repeat(60).dimmed(),);
                for s in &ctx.recent_seals {
                    let spec_part = s
                        .spec_id
                        .as_deref()
                        .map(|id| format!("  {}", id.dimmed()))
                        .unwrap_or_default();
                    println!(
                        "  {}  {}  {}  {} file{}{}",
                        s.id[..8.min(s.id.len())].yellow(),
                        s.agent.cyan(),
                        s.summary,
                        s.files_changed,
                        if s.files_changed == 1 { "" } else { "s" },
                        spec_part,
                    );
                }
            }

            // ── Integration risk (only if not low) ──────────────────────
            if !ctx.integration_risk.is_low() {
                println!();
                println!(
                    "  {} {} (score: {})",
                    "Risk:".bold(),
                    color_risk_level(&ctx.integration_risk.level),
                    ctx.integration_risk.score,
                );
                for f in &ctx.integration_risk.factors {
                    println!("    {} {f}", "-".dimmed());
                }
            }

            // ── Convergence warning ─────────────────────────────────────
            if ctx.convergence_recommended {
                println!();
                println!(
                    "  {} Diverged branches detected. Run {}.",
                    "CONVERGE:".yellow().bold(),
                    "writ converge-all".cyan(),
                );
            }

            // ── Stale specs ─────────────────────────────────────────────
            if !ctx.stale_specs.is_empty() {
                println!();
                println!(
                    "  {} {}",
                    "Stale:".yellow().bold(),
                    format!("{} spec(s) inactive", ctx.stale_specs.len()).dimmed(),
                );
            }

            // ── Scope violations ────────────────────────────────────────
            if !ctx.file_scope_violations.is_empty() {
                println!();
                println!(
                    "  {} {} violation(s)",
                    "Scope:".red().bold(),
                    ctx.file_scope_violations.len(),
                );
            }

            // ── Recommended action ──────────────────────────────────────
            if let Some(ref action) = ctx.recommended_action {
                println!();
                println!("  {} {}", "Next:".bold(), action.message,);
            }

            println!();
            print_diverged_branch_warnings(&repo);
        }
        other => {
            if let Some(formatter) = make_formatter(other, cwd) {
                println!("{}", formatter.format_context(&ctx)?);
            } else {
                // Fall back to pretty JSON for unknown formats (backward compat)
                println!("{}", serde_json::to_string_pretty(&ctx)?);
            }
        }
    }

    // C.14: Write context token so `writ seal` can verify context was run.
    let token_path = writ_core::locate::store_for(&cwd).join(".context_token");
    let _ = std::fs::write(&token_path, chrono::Utc::now().timestamp().to_string());

    Ok(())
}

fn cmd_summary(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let summary = repo.summary()?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&summary)?);
        }
        "commit" => {
            let files = summary.files_changed.len();
            if summary.convergence_recommended {
                println!(
                    "{} ({} files, {} diverged)",
                    summary.headline, files, summary.diverged_branch_count
                );
            } else {
                println!("{} ({} files)", summary.headline, files);
            }
        }
        "pr" => {
            println!("{}", summary.commit_message);
        }
        _ => {
            println!(
                "{}",
                "══════════════════════════════════════════════════════════════".bold()
            );
            println!("  {}", "WRIT SESSION SUMMARY".bold());
            println!(
                "{}",
                "══════════════════════════════════════════════════════════════".bold()
            );
            println!();
            println!("  {}", summary.headline);
            println!();

            if !summary.specs_summary.is_empty() {
                println!("  {}:", "Specs".bold());
                for s in &summary.specs_summary {
                    let icon = match s.status.as_str() {
                        "complete" => "✓".green(),
                        "in-progress" => "…".yellow(),
                        "blocked" => "✗".red(),
                        _ => "·".dimmed(),
                    };
                    println!(
                        "    {icon} {:<25} [{}] {} seal(s) by {}",
                        s.id.cyan(),
                        s.status,
                        s.seal_count,
                        s.agents.join(", ").cyan(),
                    );
                    println!("      {}", s.title);
                }
                println!();
            }

            if !summary.agents.is_empty() {
                println!("  {}:", "Agents".bold());
                for a in &summary.agents {
                    println!(
                        "    {:<20} {} seal(s) on {}",
                        a.id.cyan(),
                        a.seal_count,
                        a.specs_touched.join(", ").cyan(),
                    );
                }
                println!();
            }

            println!(
                "  {} {} seal(s), {} file(s) changed",
                "Total:".bold(),
                summary.total_seals.to_string().bold(),
                summary.files_changed.len().to_string().bold(),
            );

            if !summary.files_to_stage.is_empty() {
                println!();
                println!("  Files to stage ({}):", summary.files_to_stage.len());
                for f in &summary.files_to_stage {
                    println!("    {f}");
                }
            }

            if summary.convergence_recommended {
                println!();
                println!(
                    "  {} {} diverged branch(es) — run {} before committing.",
                    "⚠".yellow().bold(),
                    summary.diverged_branch_count,
                    "`writ converge`".cyan()
                );
            }

            println!();
            println!(
                "{}",
                "──────────────────────────────────────────────────────────────".dimmed()
            );
            println!(
                "  Commit message (use {}):",
                "`writ summary --format commit`".cyan()
            );
            println!(
                "{}",
                "──────────────────────────────────────────────────────────────".dimmed()
            );
            println!();
            let files = summary.files_changed.len();
            if summary.convergence_recommended {
                println!("  {}", summary.headline);
                println!(
                    "  ({} files, {} diverged branch(es))",
                    files, summary.diverged_branch_count
                );
            } else {
                println!("  {} ({} files)", summary.headline, files);
            }
            println!();
            println!(
                "  For full PR description: {}",
                "writ summary --format pr".cyan()
            );
            println!();
            println!(
                "{}",
                "══════════════════════════════════════════════════════════════".bold()
            );
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_status(
    cwd: &Path,
    show_completed: bool,
    show_active: bool,
    filter_agent: Option<String>,
    filter_spec: Option<String>,
    watch: bool,
    interval: u64,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // W.2: Watch mode — live-updating terminal view.
    if watch && format == "human" {
        return cmd_status_watch(
            cwd,
            show_completed,
            show_active,
            filter_agent,
            filter_spec,
            interval,
        );
    }

    let repo = Repository::open_from_dir(cwd)?;
    let mut status = repo.status()?;
    // Finding 90: doctor rides along when it is not clean.
    status.doctor = writ_core::doctor::notice(&repo);
    // Findings 301, 302: git worktrees, in their own list.
    status.worktrees = writ_core::worktree_status::worktree_statuses(&repo);

    // Machine-readable output (W.3).
    match format {
        "json" | "json-compact" | "toon" => {
            if let Some(formatter) = make_formatter(format, cwd) {
                println!("{}", formatter.format_status(&status)?);
            } else {
                // Fallback to pretty JSON if unknown format somehow.
                println!("{}", serde_json::to_string_pretty(&status)?);
            }
            return Ok(());
        }
        _ => {}
    }

    // Human-readable display with adaptive scaling.
    use writ_core::status::SpecBrief;

    // Apply filters.
    let filter_briefs = |briefs: &[SpecBrief]| -> Vec<SpecBrief> {
        briefs
            .iter()
            .filter(|b| {
                if let Some(ref agent) = filter_agent {
                    if b.agent != *agent {
                        return false;
                    }
                }
                if let Some(ref spec) = filter_spec {
                    if b.id != *spec {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect()
    };

    let completed = filter_briefs(&status.specs_completed);
    let in_progress = filter_briefs(&status.specs_in_progress);
    let stale = filter_briefs(&status.stale_specs);

    let total_specs = completed.len() + in_progress.len();

    // Header.
    let now = chrono::Local::now();
    println!();
    println!(
        "{}",
        format!(
            "── writ status ── {} ── {} ────────────",
            status.project_name,
            now.format("%-I:%M %p")
        )
        .dimmed()
    );
    println!();

    // Agent summary.
    if status.agents.total > 0 {
        if status.agents.active > 0 {
            println!(
                "  {}  {:>3} agent{}   {} spec{} in progress",
                "Active".green().bold(),
                status.agents.active,
                if status.agents.active == 1 { "" } else { "s" },
                in_progress.len(),
                if in_progress.len() == 1 { "" } else { "s" }
            );
        }
        if status.agents.done > 0 {
            println!(
                "  {}    {:>3} agent{}   {} spec{} completed (not committed)",
                "Done".cyan().bold(),
                status.agents.done,
                if status.agents.done == 1 { "" } else { "s" },
                completed.len(),
                if completed.len() == 1 { "" } else { "s" }
            );
        }
        if status.agents.idle > 0 {
            println!(
                "  {}    {:>3} agent{}",
                "Idle".dimmed().bold(),
                status.agents.idle,
                if status.agents.idle == 1 { "" } else { "s" }
            );
        }
    } else {
        println!("  No agent activity yet.");
    }

    // Adaptive scaling for spec display.
    let show_all_completed = show_completed || total_specs <= 15;
    let show_all_active = show_active || total_specs <= 5;
    let max_completed = if show_all_completed {
        completed.len()
    } else if total_specs <= 50 {
        5
    } else {
        0
    };
    let max_active = if show_all_active {
        in_progress.len()
    } else {
        0
    };

    // Completed specs.
    if !completed.is_empty() {
        println!();
        println!(
            "{}",
            "── Completed (ready to finish) ─────────────────────".dimmed()
        );
        for brief in completed.iter().take(max_completed) {
            print_spec_brief(brief);
        }
        if max_completed < completed.len() {
            println!(
                "  {} more completed spec{} (use --completed to see all)",
                completed.len() - max_completed,
                if completed.len() - max_completed == 1 {
                    ""
                } else {
                    "s"
                }
            );
        }

        println!();
        println!(
            "  {} spec{} complete · {} file{} changed · run {} when ready",
            completed.len(),
            if completed.len() == 1 { "" } else { "s" },
            status.total_files_changed,
            if status.total_files_changed == 1 {
                ""
            } else {
                "s"
            },
            "`writ finish`".bold()
        );
    }

    // In-progress specs.
    if !in_progress.is_empty() {
        println!();
        println!(
            "{}",
            "── In Progress ─────────────────────────────────────".dimmed()
        );
        if max_active > 0 {
            for brief in in_progress.iter().take(max_active) {
                print_spec_brief(brief);
            }
            if max_active < in_progress.len() {
                println!(
                    "  ... {} more (use --active to see all)",
                    in_progress.len() - max_active
                );
            }
        }
        println!(
            "  {} spec{} across {} agent{}",
            in_progress.len(),
            if in_progress.len() == 1 { "" } else { "s" },
            status.agents.active,
            if status.agents.active == 1 { "" } else { "s" }
        );
    }

    // Stale specs.
    if !stale.is_empty() {
        println!();
        println!(
            "{}",
            "── Stale ───────────────────────────────────────────".dimmed()
        );
        for brief in &stale {
            let age = chrono::Utc::now()
                .signed_duration_since(brief.last_activity)
                .num_minutes();
            let age_str = if age >= 60 {
                format!("last seal {}h ago", age / 60)
            } else {
                format!("last seal {}m ago", age)
            };
            println!(
                "  {} {}  {:<30} {:<8} {}",
                "⚠".yellow(),
                brief.id,
                brief.title,
                brief.agent,
                age_str.dimmed()
            );
        }
    }

    // Untracked changes: files modified on disk but not in any spec's seals.
    if !status.untracked_changes.is_empty() {
        println!();
        println!(
            "{}",
            "── Untracked Changes ───────────────────────────────".dimmed()
        );
        for f in &status.untracked_changes {
            println!(
                "  {}  {}  {}",
                "⚠".yellow(),
                f,
                "(not in any seal)".dimmed()
            );
        }
        println!();
        println!("  {}", "These changes have no writ attribution.".dimmed());
        println!(
            "  {}",
            "They will be included in `writ finish` but are not tracked by any spec.".dimmed()
        );
    }

    // Finding 253: work sealed with no spec, which no finish commits.
    if !status.specless.is_empty() {
        println!();
        println!(
            "{}",
            "── Sealed With No Spec ─────────────────────────────".dimmed()
        );
        for f in &status.specless {
            let seal = f
                .seal_id
                .as_deref()
                .map(|s| format!("seal {}, ", &s[..s.len().min(12)]))
                .unwrap_or_default();
            println!(
                "  {}  {}  {}",
                "⚠".yellow(),
                f.path,
                format!("({seal}no spec; no finish commits it)").dimmed()
            );
        }
        println!();
        println!(
            "  {}",
            "Adopt it into a spec: `writ doctor` prints the line.".dimmed()
        );
    }

    // Findings 301, 302: git worktrees in their own block, never as
    // workspaces and never with converge-all advice.
    print_worktrees_block(&status.worktrees);

    // WV.7: Tasks section — specs with associated workspaces. A git
    // worktree's specs are in the Worktrees block instead.
    let all_specs = repo.list_specs()?;
    let is_worktree_ws = |name: &str| {
        writ_core::workspace::WorkspaceConfig::load(repo.writ_dir(), name)
            .is_some_and(|c| c.is_git_worktree())
    };
    let task_specs: Vec<_> = all_specs
        .iter()
        .filter(|s| s.workspace.as_deref().is_some_and(|w| !is_worktree_ws(w)))
        .collect();

    if !task_specs.is_empty() {
        println!();
        println!(
            "{}",
            "── Tasks ───────────────────────────────────────────".dimmed()
        );

        for spec in &task_specs {
            let status_str = format!("{:?}", spec.status).to_lowercase();
            let seal_count = spec.sealed_by.len();
            let seal_str = if seal_count == 1 {
                "1 seal".to_string()
            } else {
                format!("{} seals", seal_count)
            };

            let display = if spec.status == writ_core::spec::SpecStatus::Complete {
                format!("  {:<24} {}   ({})", spec.id, "complete".green(), seal_str)
            } else {
                format!("  {:<24} {:<10} {}", spec.id, seal_str, status_str.yellow())
            };
            println!("{display}");
        }

        let task_complete = task_specs
            .iter()
            .filter(|s| s.status == writ_core::spec::SpecStatus::Complete)
            .count();
        let task_in_progress = task_specs.len() - task_complete;
        println!();
        println!(
            "  {} complete / {} in progress",
            task_complete, task_in_progress
        );
        if task_complete > 0 {
            println!(
                "  Run {} when ready, or {} to converge and commit.",
                "`writ converge-all`".bold(),
                "`writ finish`".bold()
            );
        }
    }

    // Workspace overview (WS.18): show when multiple workspaces exist. A
    // git worktree's state is not a workspace here (finding 301).
    let workspaces: Vec<_> = repo
        .list_workspaces()?
        .into_iter()
        .filter(|w| !is_worktree_ws(&w.name))
        .collect();
    if workspaces.len() > 1 {
        println!();
        println!(
            "{}",
            "── Workspaces ──────────────────────────────────────".dimmed()
        );
        for ws in &workspaces {
            let path_str = if ws.is_main {
                ".".to_string()
            } else {
                ws.path.display().to_string()
            };

            // Count specs by status for this workspace.
            let ws_specs: Vec<_> = all_specs
                .iter()
                .filter(|s| {
                    if ws.is_main {
                        s.workspace.is_none() || s.workspace.as_deref() == Some("main")
                    } else {
                        s.workspace.as_deref() == Some(&ws.name)
                    }
                })
                .collect();
            let ws_complete = ws_specs
                .iter()
                .filter(|s| s.status == writ_core::spec::SpecStatus::Complete)
                .count();
            let ws_in_progress = ws_specs
                .iter()
                .filter(|s| s.status == writ_core::spec::SpecStatus::InProgress)
                .count();

            let suffix = if ws.is_main {
                "  base workspace".to_string()
            } else if ws_complete == ws_specs.len() && !ws_specs.is_empty() {
                format!("  {} complete ← ready to converge", ws_complete)
            } else {
                let mut parts = Vec::new();
                if ws_complete > 0 {
                    parts.push(format!("{} complete", ws_complete));
                }
                if ws_in_progress > 0 {
                    parts.push(format!("{} in-progress", ws_in_progress));
                }
                if parts.is_empty() {
                    String::new()
                } else {
                    format!("  {}", parts.join(", "))
                }
            };

            println!(
                "  {:<20} {:<25} {} specs{}",
                ws.name,
                path_str,
                ws_specs.len(),
                suffix
            );
        }
    }

    // Empty state.
    if completed.is_empty() && in_progress.is_empty() {
        println!();
        println!(
            "  No specs yet. Create one with {}.",
            "`writ spec add`".bold()
        );
    }

    println!();

    if let Some(ref d) = status.doctor {
        print_doctor_section(d);
    }

    Ok(())
}

/// W.2: Watch mode — live-updating terminal view with keyboard shortcuts.
fn cmd_status_watch(
    cwd: &Path,
    show_completed: bool,
    show_active: bool,
    filter_agent: Option<String>,
    filter_spec: Option<String>,
    interval: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    use crossterm::{
        event::{self, Event, KeyCode, KeyEvent},
        terminal::{self, ClearType},
    };
    use std::io::Write;
    use std::time::Duration;

    terminal::enable_raw_mode()?;

    let result = (|| -> Result<Option<&str>, Box<dyn std::error::Error>> {
        loop {
            // Clear screen and move cursor to top.
            let mut stdout = std::io::stdout();
            crossterm::execute!(
                stdout,
                terminal::Clear(ClearType::All),
                crossterm::cursor::MoveTo(0, 0)
            )?;

            // Render status.
            let repo = Repository::open_from_dir(cwd)?;
            let status = repo.status()?;

            let now = chrono::Local::now();
            println!(
                "{}",
                format!(
                    "── writ status ── {} ── LIVE ({}s) ── {} ────────────",
                    status.project_name,
                    interval,
                    now.format("%-I:%M:%S %p")
                )
                .dimmed()
            );
            println!();

            // Agent summary.
            if status.agents.total > 0 {
                if status.agents.active > 0 {
                    println!(
                        "  {}  {:>3} agent{}   {} spec{} in progress",
                        "Active".green().bold(),
                        status.agents.active,
                        if status.agents.active == 1 { "" } else { "s" },
                        status.specs_in_progress.len(),
                        if status.specs_in_progress.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    );
                }
                if status.agents.done > 0 {
                    println!(
                        "  {}    {:>3} agent{}   {} spec{} completed",
                        "Done".cyan().bold(),
                        status.agents.done,
                        if status.agents.done == 1 { "" } else { "s" },
                        status.specs_completed.len(),
                        if status.specs_completed.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    );
                }
            } else {
                println!("  No agent activity yet.");
            }

            // Completed specs.
            let completed: Vec<_> = status
                .specs_completed
                .iter()
                .filter(|b| {
                    filter_agent.as_ref().is_none_or(|a| b.agent == *a)
                        && filter_spec.as_ref().is_none_or(|s| b.id == *s)
                })
                .collect();

            if !completed.is_empty() {
                println!();
                println!(
                    "{}",
                    "── Completed ───────────────────────────────────────".dimmed()
                );
                let max = if show_completed {
                    completed.len()
                } else {
                    5.min(completed.len())
                };
                for brief in completed.iter().take(max) {
                    print_spec_brief(brief);
                }
                if max < completed.len() {
                    println!("  ... {} more", completed.len() - max);
                }
            }

            // In-progress specs.
            let active: Vec<_> = status
                .specs_in_progress
                .iter()
                .filter(|b| {
                    filter_agent.as_ref().is_none_or(|a| b.agent == *a)
                        && filter_spec.as_ref().is_none_or(|s| b.id == *s)
                })
                .collect();

            if !active.is_empty() {
                println!();
                println!(
                    "{}",
                    "── In Progress ─────────────────────────────────────".dimmed()
                );
                let max = if show_active {
                    active.len()
                } else {
                    5.min(active.len())
                };
                for brief in active.iter().take(max) {
                    print_spec_brief(brief);
                }
                if max < active.len() {
                    println!("  ... {} more", active.len() - max);
                }
            }

            // Stale.
            if !status.stale_specs.is_empty() {
                println!();
                println!(
                    "{}",
                    "── Stale ───────────────────────────────────────────".dimmed()
                );
                for brief in &status.stale_specs {
                    println!(
                        "  {} {}  {}  (possibly stale)",
                        "⚠".yellow(),
                        brief.id,
                        brief.title
                    );
                }
            }

            println!();
            println!("  {}", "Press q to quit · f to finish · d to diff".dimmed());
            stdout.flush()?;

            // Poll for keyboard input until interval expires.
            let poll_timeout = Duration::from_secs(interval);
            if event::poll(poll_timeout)? {
                if let Event::Key(KeyEvent { code, .. }) = event::read()? {
                    match code {
                        KeyCode::Char('q') | KeyCode::Esc => return Ok(None),
                        KeyCode::Char('f') => return Ok(Some("finish")),
                        KeyCode::Char('d') => return Ok(Some("diff")),
                        _ => {}
                    }
                }
            }
        }
    })();

    terminal::disable_raw_mode()?;

    // Handle post-watch command dispatch.
    match result {
        Ok(Some("finish")) => {
            println!();
            cmd_finish(
                cwd,
                FinishOpts {
                    full: false,
                    dry_run: false,
                    yes: false,
                    cleanup: false,
                    no_cleanup: false,
                    include_unsealed: false,
                    archive_unclaimed: false,
                    strict: false,
                    no_check: false,
                    force: false,
                    receipt: None,
                    no_notes: false,
                },
                "single",
            )?;
        }
        Ok(Some("diff")) => {
            println!();
            let format = resolve_format(None, cwd, "human");
            cmd_diff(
                cwd, None, None, &format, None, None, false, false, None, false, false, false,
            )?;
        }
        Ok(_) => {} // quit
        Err(e) => return Err(e),
    }

    Ok(())
}

/// Print a single SpecBrief line for status display.
fn print_spec_brief(brief: &writ_core::status::SpecBrief) {
    let age = chrono::Utc::now()
        .signed_duration_since(brief.last_activity)
        .num_minutes();
    let age_str = if age < 1 {
        "just now".to_string()
    } else if age < 60 {
        format!("{}m ago", age)
    } else {
        format!("{}h ago", age / 60)
    };

    println!(
        "  {}  {:<30} {:<8} {} seal{}   {}",
        brief.id,
        brief.title,
        brief.agent,
        brief.seal_count,
        if brief.seal_count == 1 { " " } else { "s" },
        age_str.dimmed()
    );
}

/// Flags for `writ finish`.
struct FinishOpts {
    full: bool,
    dry_run: bool,
    yes: bool,
    cleanup: bool,
    no_cleanup: bool,
    include_unsealed: bool,
    archive_unclaimed: bool,
    strict: bool,
    no_check: bool,
    force: bool,
    receipt: Option<PathBuf>,
    no_notes: bool,
}

fn cmd_finish(
    cwd: &Path,
    opts: FinishOpts,
    strategy: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;
    use writ_core::git_ops::Git2Ops;
    let FinishOpts {
        full,
        dry_run,
        yes,
        cleanup,
        no_cleanup,
        include_unsealed,
        archive_unclaimed,
        strict,
        no_check,
        force,
        receipt,
        no_notes,
    } = opts;

    let mut repo = Repository::open_from_dir(cwd)?;
    finish_doctor_gate(&repo, force, dry_run)?;

    // WV.6: Auto-converge outstanding workspaces before finishing. A git
    // worktree's workspace is never one of them (sprint 12 item 2: it is
    // folded from its fork point below, and writ never removes a worktree).
    let git_worktrees: std::collections::HashSet<String> =
        writ_core::convergence::worktree::git_worktree_workspaces(&repo)
            .into_iter()
            .collect();
    let workspaces = repo.list_workspaces()?;
    let non_main_ws: Vec<_> = workspaces
        .iter()
        .filter(|ws| !ws.is_main && !git_worktrees.contains(&ws.name))
        .collect();
    if !non_main_ws.is_empty() {
        let ws_names: Vec<String> = non_main_ws.iter().map(|ws| ws.name.clone()).collect();
        println!(
            "  {} {} {} workspace{}...",
            "→".dimmed(),
            if dry_run {
                "Would converge"
            } else {
                "Converging"
            },
            ws_names.len(),
            if ws_names.len() == 1 { "" } else { "s" }
        );
        let report = repo.converge_workspaces(&ws_names, "three-way-merge", dry_run)?;
        if !report.escalations.is_empty() {
            eprintln!();
            eprintln!(
                "{} {} escalation{} need resolution:",
                "error:".red().bold(),
                report.escalations.len(),
                if report.escalations.len() == 1 {
                    ""
                } else {
                    "s"
                }
            );
            for esc in &report.escalations {
                eprintln!("  {} {}", "·".red(), esc.file_path);
            }
            eprintln!();
            eprintln!(
                "  Resolve escalations before finishing. Run {} to see details.",
                "`writ converge-all --dry-run`".bold()
            );
            if !dry_run {
                let files: Vec<String> = report
                    .escalations
                    .iter()
                    .map(|e| e.file_path.clone())
                    .collect();
                finish::record_refusal(
                    &repo,
                    writ_core::doctor::FinishRefusal::ConvergenceConflict,
                    "workspace convergence has unresolved escalations",
                    &ws_names,
                    &files,
                );
            }
            return Err("convergence has unresolved escalations".into());
        }
        if report.is_clean {
            println!(
                "  {} Converged {} file{} cleanly.",
                "✓".green(),
                report.total_auto_merged,
                if report.total_auto_merged == 1 {
                    ""
                } else {
                    "s"
                }
            );
        }
    }

    // Sprint 12 item 2: fold each git worktree's done work into main.
    let folds = finish::fold_worktrees(&mut repo, dry_run)?;

    // V3: Finalize seal-tree convergence (backstop).
    // Runs convergence for any completed specs with overlapping files that
    // haven't been converged yet. Then materializes the shadow results to disk.
    match repo.finalize_convergence() {
        Ok(conv_report) => {
            // Finding 62: lines another spec added that a spec's version
            // did not carry were kept; tell the user how to remove them.
            // Finding 104: only when the merged result finish commits
            // holds them; a notice never claims a line it lacks.
            for n in writ_core::convergence::survival::notices_that_hold(&repo, &conv_report) {
                eprintln!("  {} {}", "notice:".yellow().bold(), n.message);
            }
            if !conv_report.merged_files.is_empty() {
                if !conv_report.escalations.is_empty() {
                    eprintln!();
                    eprintln!(
                        "{} Seal-tree convergence found {} unresolved conflict{}:",
                        "error:".red().bold(),
                        conv_report.escalations.len(),
                        if conv_report.escalations.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    );
                    for esc in &conv_report.escalations {
                        eprintln!("  {} {}: {}", "·".red(), esc.file_path, esc.reason);
                    }
                    eprintln!();
                    let survival = print_survival_losses(&repo, &conv_report.escalations);
                    if !dry_run {
                        record_escalation_refusal(&repo, &conv_report.escalations, survival);
                    }
                    if survival {
                        return Err("finish refused: the merge would lose sealed lines".into());
                    }
                    eprintln!(
                        "  Resolve conflicts before finishing. Run {} to preview.",
                        "`writ converge-all --dry-run`".bold()
                    );
                    return Err("convergence has unresolved conflicts".into());
                }

                if !dry_run {
                    repo.materialize_convergence(&conv_report)?;
                }

                println!(
                    "  {} Seal-tree convergence: {} file{} merged across {} specs.",
                    "✓".green(),
                    conv_report.merged_files.len(),
                    if conv_report.merged_files.len() == 1 {
                        ""
                    } else {
                        "s"
                    },
                    conv_report.specs_converged.len(),
                );
            }
        }
        Err(e) => {
            // Convergence is best-effort — warn but don't block finish.
            eprintln!(
                "  {} Seal-tree convergence check failed: {}",
                "⚠".yellow(),
                e
            );
        }
    }

    // Gather completed specs for display
    let specs = repo.list_specs()?;
    let committable: Vec<_> = specs
        .iter()
        .filter(|s| s.is_committable() && !folds.holds(&s.id))
        .collect();
    if committable.is_empty() && !folds.skipped.is_empty() {
        folds.print_block();
        return Err(Box::new(
            folds
                .closing(0, dry_run)
                .expect("a skipped worktree gives a closing line"),
        ));
    }
    let in_progress: Vec<_> = specs
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                writ_core::spec::SpecStatus::InProgress | writ_core::spec::SpecStatus::Pending
            ) && !matches!(
                s.lifecycle_state,
                writ_core::spec::LifecycleState::Cancelled
            )
        })
        .collect();

    if committable.is_empty() && !specs.is_empty() && !include_unsealed {
        // S.1: with specs in use, only completed specs' sealed work is
        // committed. Unsealed changes need --include-unsealed.
        let plan = repo.finish_plan(&[])?;
        // Finding 253: "nothing to commit" only when nothing sealed waits.
        if repo.specless_files().unwrap_or_default().is_empty() {
            println!("Nothing to commit — no completed specs.");
        } else {
            println!("No completed specs; nothing was committed.");
        }
        print_finish_left_out(repo.root(), &plan, false);
        println!();
        println!(
            "  {} Use `writ spec done <id>` to mark a spec as complete.",
            "→".dimmed()
        );
        return Ok(());
    }

    if committable.is_empty() {
        // No specs at all (or --include-unsealed): commit the working tree.
        // Finding 255: the staging list is git's view, computed once here;
        // the dry run prints it, the commit stages exactly it, and the
        // subject counts it. A generated file git does not track is the
        // user's to commit (findings 237, 239), so it is not on the list.
        let summary = repo.summary()?;
        let files: Vec<String> = writ_core::git_ops::working_tree_changes(repo.root())?
            .into_iter()
            .filter(|(p, untracked)| !(*untracked && writ_core::template::is_generated(p)))
            .map(|(p, _)| p)
            .collect();
        if files.is_empty() {
            println!("Nothing to commit — no completed specs and no changes.");
            println!();
            println!(
                "  {} Use `writ spec done <id>` to mark a spec as complete.",
                "→".dimmed()
            );
            println!(
                "  {} Use `writ status` to see current progress.",
                "→".dimmed()
            );
            return Ok(());
        }

        let commit_message = legacy_commit_message(&summary, files.len(), full);
        return finish_legacy(repo.root(), &commit_message, &files, dry_run, full);
    }

    // Show what we're about to commit
    println!();
    println!("{}", "Completed specs ready to commit:".bold());
    for s in &committable {
        // Finding 68: specs closed without -s show their title.
        let summary_hint = s.completion_summary.as_deref().unwrap_or(&s.title);
        println!("  {} {} — {}", "✓".green(), s.id.cyan(), summary_hint);
    }

    if !in_progress.is_empty() {
        println!();
        println!("{}", "In-progress specs (not included):".dimmed());
        for s in &in_progress {
            let seal_count = s.sealed_by.len();
            // Fold review (2026-12-28): a spec claimed by a running process
            // is live work, not abandoned.
            let live = s.claimed_by.is_some()
                && matches!(
                    writ_core::doctor::stale_verdict_here(repo.writ_dir(), s),
                    writ_core::doctor::StaleVerdict::Alive(_)
                );
            if live {
                println!(
                    "  {} {} {}",
                    "⚠".yellow(),
                    s.id.yellow(),
                    "(claimed by a running process)".dimmed()
                );
            } else if seal_count == 0 {
                println!(
                    "  {} {} {}",
                    "⚠".yellow(),
                    s.id.yellow(),
                    "(0 seals — possibly abandoned)".dimmed()
                );
            } else {
                println!("  {} {}", "·".dimmed(), s.id.dimmed());
            }
        }
    }

    // Generate commit message from committable specs (not all specs).
    let fold_body = folds.body_lines();
    let commit_message = {
        let seal_counts: Vec<usize> = committable
            .iter()
            .map(|s| repo.spec_seals(&s.id).map(|v| v.len()).unwrap_or(0))
            .collect();
        let first_title = subject_lead(&committable, &seal_counts);
        let first_title = first_title.as_deref().unwrap_or("writ changes");
        if committable.len() == 1 {
            format!("writ: {}", first_title)
        } else {
            format!(
                "writ: {} features complete — {}, +{} more ({} specs)",
                committable.len(),
                first_title,
                committable.len() - 1,
                committable.len(),
            )
        }
    };
    // Sprint 12 item 2: the commit body names each converged and each
    // skipped worktree.
    let commit_message = if fold_body.is_empty() {
        commit_message
    } else {
        format!("{commit_message}\n\n{}", fold_body.join("\n"))
    };

    println!();
    println!("{}:", "Commit message".bold());
    println!("  {}", commit_message.lines().next().unwrap_or(""));
    if full {
        for line in commit_message.lines().skip(1) {
            println!("  {}", line);
        }
    }
    println!("Strategy: {}", strategy);

    // S.1: stage only paths the completed specs sealed, with sealed content.
    let committable_ids: Vec<String> = committable.iter().map(|s| s.id.clone()).collect();
    let mut plan = repo.finish_plan(&committable_ids)?;
    // Finding 300: a done spec held back because its worktree was skipped
    // says so, not "not done yet".
    let in_skipped: Vec<String> =
        plan.in_progress
            .iter()
            .filter_map(|(p, spec)| {
                folds.held.get(spec).map(|(wt, why)| {
                    format!("{p} (spec {spec}): its worktree {wt} was skipped, {why}")
                })
            })
            .collect();
    plan.in_progress.retain(|(_, spec)| !folds.holds(spec));
    print_finish_left_out(repo.root(), &plan, include_unsealed);
    if !in_skipped.is_empty() {
        println!();
        println!(
            "{}",
            format!(
                "Left out: in a worktree that was skipped ({}):",
                in_skipped.len()
            )
            .yellow()
            .bold()
        );
        for l in &in_skipped {
            println!("  {}  {l}", "·".yellow());
        }
    }

    if dry_run {
        folds.print_block();
        println!();
        println!("{}", "DRY RUN — no changes made.".yellow().bold());
        println!();
        let mut files: Vec<&str> = plan.stage.iter().map(|(p, _)| p.as_str()).collect();
        if include_unsealed {
            files.extend(plan.unsealed.iter().map(|p| p.as_str()));
        }
        println!("Files that would be staged ({}):", files.len());
        for f in files {
            println!("  {f}");
        }
        // Ruling (CC): a dry run that would skip a worktree exits 1 too.
        if let Some(e) = folds.closing(committable.len(), true) {
            return Err(Box::new(e));
        }
        return Ok(());
    }

    // Confirm unless --yes
    if !yes {
        print!("\nProceed? [Y/n] ");
        std::io::Write::flush(&mut std::io::stdout())?;
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        let input = input.trim().to_lowercase();
        if input == "n" || input == "no" {
            println!("Aborted.");
            return Ok(());
        }
    }

    // Open git repo via GitOps
    let git = Git2Ops::open(cwd)?;

    // S.2: every strategy commits through one engine: sealed content only,
    // dependency order for per-spec, staged tree checked before each commit.
    let commit_opts = finish::CommitOptions {
        include_unsealed,
        strict,
        check: finish::resolve_check(&repo, no_check),
        force,
        receipt,
        notes: !no_notes && writ_core::notes::notes_enabled(repo.writ_dir()),
        worktrees: folds.note_worktrees(&repo),
        exit: if folds.skipped.is_empty() { 0 } else { 1 },
    };
    let committable_specs: Vec<Spec> = committable.iter().map(|s| (*s).clone()).collect();
    let made = finish::commit_specs(
        &repo,
        &git,
        &committable_specs,
        strategy,
        &commit_message,
        &commit_opts,
    )?;
    if made.is_empty() {
        println!("Nothing to commit — sealed content already matches HEAD.");
    }
    for c in &made {
        println!(
            "  {} Committed {} — {}",
            "✓".green().bold(),
            c.hash[..c.hash.len().min(8)].cyan(),
            c.message.lines().next().unwrap_or("")
        );
    }
    let landed: usize = made.iter().map(|c| c.spec_ids.len()).sum();
    if landed > 0 {
        println!(
            "  {} {} spec(s) marked as committed.",
            "✓".green().bold(),
            landed
        );
    }
    if let Some(line) = generated_untracked_line(repo.root()) {
        println!("  {} {line}", "·".dimmed());
    }
    // Sprint 12 item 2: the commit carried the converge seals (finding 299:
    // only now are they no longer pending), then the "Worktrees" block.
    folds.committed(&repo);
    folds.print_block();
    folds.print_removable();

    // WV.6: Workspace cleanup after successful commit.
    if !non_main_ws.is_empty() {
        println!();
        println!(
            "  {} {} task{} committed.",
            "✓".green().bold(),
            non_main_ws.len(),
            if non_main_ws.len() == 1 { "" } else { "s" }
        );

        let should_cleanup = if no_cleanup {
            false
        } else if cleanup || yes {
            true
        } else {
            use std::io::IsTerminal;
            if std::io::stdin().is_terminal() {
                print!("\n  Clean up workspaces? [Y/n]: ");
                std::io::Write::flush(&mut std::io::stdout())?;
                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                let input = input.trim().to_lowercase();
                input.is_empty() || input == "y" || input == "yes"
            } else {
                false
            }
        };

        if should_cleanup {
            for ws in &non_main_ws {
                if ws.path.exists() {
                    if let Err(e) = std::fs::remove_dir_all(&ws.path) {
                        eprintln!("  warning: could not remove {}: {}", ws.path.display(), e);
                    } else {
                        println!("  removed {}/", ws.path.display());
                    }
                }
                let _ = repo.delete_workspace(&ws.name, true);
            }
        }
    }

    // Finding 46: finish never cancels or archives specs as a side effect.
    // Zero-seal unclaimed specs are listed; --archive-unclaimed archives them.
    let unclaimed = repo.unclaimed_zero_seal_specs().unwrap_or_default();
    if !unclaimed.is_empty() {
        if archive_unclaimed {
            let archived = repo.archive_orphaned_specs()?;
            println!(
                "  {} {} unclaimed zero-seal spec(s) archived (--archive-unclaimed): {}",
                "✓".green().bold(),
                archived.len(),
                archived.join(", ")
            );
        } else {
            println!();
            println!(
                "{}",
                format!(
                    "Open specs with no seals and no claim ({}), left as they are:",
                    unclaimed.len()
                )
                .dimmed()
            );
            for s in &unclaimed {
                println!("  {}  {} {}", "·".dimmed(), s.id, s.title.dimmed());
            }
            println!("  {}", "Pass --archive-unclaimed to archive them.".dimmed());
        }
    }

    // Auto-GC: if enabled, prune committed objects when threshold is exceeded.
    {
        let writ_dir = writ_core::locate::store_for(&cwd);
        let gc_config = writ_core::gc::GcConfig::load(&writ_dir).unwrap_or_default();
        let store_clean = match writ_core::gc::check_store(&writ_dir) {
            Ok(check) => check.is_clean(),
            Err(e) => {
                eprintln!(
                    "  {} Auto-GC skipped: store check failed: {e}",
                    "!".yellow()
                );
                false
            }
        };
        if gc_config.auto_gc_enabled() && !store_clean {
            eprintln!(
                "  {} Auto-GC skipped: referenced objects are missing; run `writ verify --all-chains`.",
                "!".yellow()
            );
        } else if gc_config.auto_gc_enabled() {
            let all_seals = writ_core::gc::load_all_seals(&writ_dir).unwrap_or_default();
            let orphans =
                writ_core::gc::find_orphaned_objects(&writ_dir, &all_seals).unwrap_or_default();
            let object_count = orphans.len();

            if object_count > gc_config.auto_gc_threshold() {
                let specs = repo.list_specs().unwrap_or_default();
                let plan = writ_core::gc::GcPlan::generate_committed(
                    &writ_dir,
                    &specs,
                    gc_config.auto_gc_keep_days(),
                )
                .ok();

                if let Some(plan) = plan {
                    if !plan.actions.is_empty() {
                        let result = writ_core::gc::execute_plan(&writ_dir, &plan, &specs).ok();
                        if let Some(r) = result {
                            if r.objects_pruned > 0 {
                                println!(
                                    "  {} Auto-GC: pruned {} object(s), freed {:.1} MB.",
                                    "✓".green(),
                                    r.objects_pruned,
                                    r.bytes_freed as f64 / 1_048_576.0
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    println!();
    if let Some(line) = finish::notes_push_line(&git, &made) {
        println!("{line}");
    }
    println!("  {} Run `git push` when ready.", "→".dimmed());

    // Ruling (CC): a skipped worktree is never a silent half success.
    if let Some(e) = folds.closing(landed, false) {
        return Err(Box::new(e));
    }
    Ok(())
}

/// A group of specs sharing a common directory prefix for grouped commit strategy.
struct SpecGroup<'a> {
    /// Human-readable label for this group (the common directory prefix or fallback).
    label: String,
    /// Specs in this group.
    specs: Vec<&'a writ_core::spec::Spec>,
}

/// Compute logical groupings of specs by common directory prefix of their file_scope.
///
/// Algorithm:
/// 1. For each spec, compute the common directory prefix of its changed files.
/// 2. Group specs sharing the same prefix.
/// 3. Specs with empty file_scope go into a "misc" catch-all group.
fn compute_spec_groups<'a>(specs: &[&'a writ_core::spec::Spec]) -> Vec<SpecGroup<'a>> {
    use std::collections::BTreeMap;

    let mut prefix_groups: BTreeMap<String, Vec<&'a writ_core::spec::Spec>> = BTreeMap::new();

    for spec in specs {
        let prefix = common_directory_prefix(&spec.file_scope);
        prefix_groups.entry(prefix).or_default().push(spec);
    }

    prefix_groups
        .into_iter()
        .map(|(prefix, group_specs)| {
            let label = if prefix.is_empty() {
                "misc".to_string()
            } else {
                prefix
            };
            SpecGroup {
                label,
                specs: group_specs,
            }
        })
        .collect()
}

/// Compute the common directory prefix for a list of file paths.
///
/// Examples:
/// - `["src/storage/zstd.rs", "src/storage/compress.rs"]` → `"src/storage/"`
/// - `["src/a.rs", "tests/b.rs"]` → `""` (no common prefix beyond root)
/// - `["crates/writ-py/src/lib.rs"]` → `"crates/writ-py/src/"`
/// - `[]` → `""`
fn common_directory_prefix(paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }

    // Extract directory portions of each path
    let dirs: Vec<&str> = paths
        .iter()
        .map(|p| {
            match p.rfind('/') {
                Some(i) => &p[..=i], // include trailing slash
                None => "",          // file in root
            }
        })
        .collect();

    if dirs.is_empty() {
        return String::new();
    }

    // Find common prefix across all directory strings
    let first = dirs[0];
    let mut common_len = first.len();

    for dir in &dirs[1..] {
        common_len = first
            .chars()
            .zip(dir.chars())
            .take(common_len)
            .take_while(|(a, b)| a == b)
            .count();
        if common_len == 0 {
            return String::new();
        }
    }

    let prefix = &first[..common_len];

    // Trim to last '/' boundary so we don't split mid-directory
    match prefix.rfind('/') {
        Some(i) => prefix[..=i].to_string(),
        None => String::new(),
    }
}

/// Legacy finish path: no spec awareness, just stage and commit.
/// Print what `writ finish` leaves out, each list under its own heading.
fn print_finish_left_out(root: &Path, plan: &writ_core::repo::FinishPlan, include_unsealed: bool) {
    use colored::Colorize;
    // Finding 75: a file identical to git HEAD is not left out of anything.
    let unsealed = writ_core::doctor::differs_from_head(root, &plan.unsealed);
    let section = |title: &str, items: &[String]| {
        if items.is_empty() {
            return;
        }
        println!();
        println!("{}", format!("{title} ({}):", items.len()).yellow().bold());
        for f in items {
            println!("  {}  {}", "·".yellow(), f);
        }
    };
    if include_unsealed {
        section(
            "Included with --include-unsealed: changed since sealed (working-tree content)",
            &plan.drift,
        );
        section(
            "Included with --include-unsealed: not sealed by any completed spec",
            &plan.unsealed,
        );
    } else {
        section(
            "Changed after sealing: the SEALED version is committed, later edits stay uncommitted (seal them, then finish again)",
            &plan.drift,
        );
        section(
            "Left out: not sealed by any completed spec (pass --include-unsealed to commit them)",
            &unsealed,
        );
    }
    let in_progress: Vec<String> = plan
        .in_progress
        .iter()
        .map(|(p, spec)| format!("{p} (spec {spec})"))
        .collect();
    section(
        "Left out: sealed under specs that are not done yet",
        &in_progress,
    );
    // Finding 249: a shared path whose done spec's content cannot be made.
    let held: Vec<String> = plan
        .held
        .iter()
        .map(|(p, why)| format!("{p} ({why})"))
        .collect();
    section(
        "Left out: the done spec's sealed content cannot be produced",
        &held,
    );
    // Finding 253: work a seal with no spec holds; no finish commits it.
    let specless: Vec<String> = Repository::open_from_dir(root)
        .and_then(|r| r.specless_files())
        .unwrap_or_default()
        .into_iter()
        .map(|f| {
            let seal = f
                .seal_id
                .as_deref()
                .map(|s| format!(", seal {}", &s[..s.len().min(12)]))
                .unwrap_or_default();
            format!("{} (sealed with no spec{seal})", f.path)
        })
        .collect();
    section(
        "Left out: sealed with no spec (`writ doctor` prints the line that adopts them into a spec)",
        &specless,
    );
}

/// Run the doctor fast tier before finish. Red findings refuse (recording a
/// `finish_refused` event) unless `--force`; yellow findings are printed and
/// finish continues. A dry run prints what finish would do and never records.
fn finish_doctor_gate(
    repo: &Repository,
    force: bool,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;
    let report = writ_core::doctor::run(repo)?;
    if report.clean {
        // Finding 112: a check mark only when both tiers are green. Finding
        // 238: the cross only for red; any other state (not run, changed
        // since the last green) is not yet green, a neutral dot.
        use writ_core::convergence::survival::SurvivalState;
        let marker = match SurvivalState::current(repo) {
            s if s.is_safe() => "✓".green(),
            SurvivalState::Red { .. } => "✗".red().bold(),
            _ => "·".dimmed(),
        };
        println!("  {marker} doctor: {}", report.headline);
        return Ok(());
    }
    print_doctor_human(&report);
    println!();
    if !report.blocks_finish() {
        return Ok(());
    }
    if force {
        eprintln!(
            "{} --force: finishing despite {} red doctor finding(s)",
            "warning:".yellow().bold(),
            report.red
        );
        return Ok(());
    }
    if dry_run {
        println!("  dry run: finish would refuse on the red finding(s) above (or pass --force)");
        return Ok(());
    }
    let red: Vec<&writ_core::doctor::DoctorFinding> = report
        .findings
        .iter()
        .filter(|f| f.severity == writ_core::doctor::Severity::Red)
        .collect();
    let mut checks: Vec<String> = red.iter().map(|f| f.check.clone()).collect();
    checks.dedup();
    let mut files: Vec<String> = red.iter().flat_map(|f| f.paths.clone()).collect();
    files.sort();
    files.dedup();
    let specs: Vec<String> = repo
        .list_specs()?
        .into_iter()
        .filter(|s| s.is_committable())
        .map(|s| s.id)
        .collect();
    finish::record_refusal(
        repo,
        writ_core::doctor::FinishRefusal::DoctorRed,
        &format!("doctor red: {}", checks.join(", ")),
        &specs,
        &files,
    );
    Err(format!(
        "finish refused: {} red doctor finding(s); run each fix above, or pass --force",
        report.red
    )
    .into())
}

/// Record a seal-tree convergence refusal: `survival_check` when any
/// escalation is a merge loss, else `convergence_conflict`.
fn record_escalation_refusal(
    repo: &Repository,
    escalations: &[writ_core::convergence::PipelineEscalation],
    survival: bool,
) {
    let mut specs: Vec<String> = escalations
        .iter()
        .flat_map(|e| [e.left_spec.clone(), e.right_spec.clone()])
        .collect();
    specs.sort();
    specs.dedup();
    let mut files: Vec<String> = escalations.iter().map(|e| e.file_path.clone()).collect();
    files.sort();
    files.dedup();
    let (reason, details) = if survival {
        (
            writ_core::doctor::FinishRefusal::SurvivalCheck,
            "the merge would lose sealed lines",
        )
    } else {
        (
            writ_core::doctor::FinishRefusal::ConvergenceConflict,
            "seal-tree convergence has unresolved conflicts",
        )
    };
    finish::record_refusal(repo, reason, details, &specs, &files);
}

/// Explain merge-survival escalations (a spec's own sealed lines missing
/// from the merge): name spec, path and lines, say the merge was refused,
/// and point at the seal and `spec reopen`. Returns true when any were
/// printed. Never suggests `--auto`, which resolves nothing.
fn print_survival_losses(
    repo: &Repository,
    escalations: &[writ_core::convergence::PipelineEscalation],
) -> bool {
    use colored::Colorize;
    let losses: Vec<_> = escalations
        .iter()
        .filter(|e| e.conflict_class == writ_core::convergence::survival::MERGE_LOSS_CLASS)
        .collect();
    if losses.is_empty() {
        return false;
    }
    eprintln!(
        "{} the merge was refused so these sealed lines are not lost:",
        "REFUSED:".red().bold()
    );
    for esc in &losses {
        let spec = &esc.right_spec;
        let seal = repo
            .spec_seals(spec)
            .ok()
            .and_then(|seals| {
                seals
                    .into_iter()
                    .find(|s| s.changes.iter().any(|c| c.path == esc.file_path))
            })
            .map(|s| s.id[..12.min(s.id.len())].to_string());
        eprintln!(
            "  {} spec {}, {}",
            "·".red(),
            spec.cyan(),
            esc.file_path.bold()
        );
        eprintln!("      {}", esc.reason);
        // Finding 109: each line with the seal that added it; the merge is
        // the remover.
        for line in writ_core::convergence::survival::escalation_lines(esc)
            .iter()
            .take(10)
        {
            let by =
                writ_core::convergence::survival::adding_seal(repo, spec, &esc.file_path, line)
                    .ok()
                    .flatten()
                    .map(|s| {
                        format!(
                            "added by seal {} of spec '{spec}'",
                            &s.id[..12.min(s.id.len())]
                        )
                    })
                    .unwrap_or_else(|| format!("sealed by spec '{spec}'"));
            eprintln!("      | {line}   ({by}; removed by the merge)");
        }
        match seal {
            Some(seal) => eprintln!("      inspect: writ show {seal} --diff"),
            None => eprintln!("      inspect: writ log --spec {spec}"),
        }
        eprintln!(
            "      then:    writ spec reopen {spec}  (restore the lines, seal, finish again)"
        );
    }
    eprintln!();
    true
}

/// Stage a finish plan: sealed content for sealed paths and, with
/// `include_unsealed`, working-tree content for drifted and unsealed paths.
/// Paths git refuses are listed under their own heading (finding 44).
fn stage_finish_plan(
    repo: &Repository,
    git: &impl writ_core::git_ops::GitOps,
    plan: &writ_core::repo::FinishPlan,
    include_unsealed: bool,
) -> Result<writ_core::git_ops::StageOutcome, Box<dyn std::error::Error>> {
    use colored::Colorize;
    let outcome = repo.stage_finish_plan(git, plan, include_unsealed)?;
    if !outcome.refused.is_empty() {
        println!();
        println!(
            "{}",
            format!(
                "Sealed but NOT staged — git refused ({}):",
                outcome.refused.len()
            )
            .red()
            .bold()
        );
        for (path, reason) in &outcome.refused {
            println!("  {}  {}: {}", "·".red(), path, reason);
        }
    }
    Ok(outcome)
}

/// Finding 255: the subject of a finish with no completed spec counts the
/// files it stages; with no seals at all it says the changes are not in
/// any seal, never "no changes". `--full` keeps the summary body.
fn legacy_commit_message(
    summary: &writ_core::repo::SummaryOutput,
    files: usize,
    full: bool,
) -> String {
    let headline = if summary.headline == "writ: no changes" {
        "writ: changes not in any seal"
    } else {
        summary.headline.as_str()
    };
    let subject = format!(
        "{headline} ({files} file{})",
        if files == 1 { "" } else { "s" }
    );
    match summary.commit_message.split_once("\n\n") {
        Some((_, body)) if full => format!("{subject}\n\n{body}"),
        _ => subject,
    }
}

fn finish_legacy(
    root: &Path,
    commit_message: &str,
    files_to_stage: &[String],
    dry_run: bool,
    full: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;

    if dry_run {
        println!("DRY RUN — would execute:");
        println!();
        println!("  git add -- <the {} file(s) below>", files_to_stage.len());
        println!(
            "  git commit -m \"{}\"",
            commit_message.lines().next().unwrap_or("")
        );
        if full {
            println!();
            println!("Full commit message:");
            println!("──────────────────────────────────────────────────────────────");
            println!("{commit_message}");
            println!("──────────────────────────────────────────────────────────────");
        }
        println!();
        println!("Files that would be staged ({}):", files_to_stage.len());
        for f in files_to_stage {
            println!("  {f}");
        }
        return Ok(());
    }

    // Finding 255: stage exactly the list the dry run prints.
    use writ_core::git_ops::{Git2Ops, GitOps};
    let git = Git2Ops::open(root)?;
    writ_core::git_ops::stage_exact(root, files_to_stage)?;

    if !git.has_staged_changes()? {
        println!("Nothing to commit — working tree clean.");
        return Ok(());
    }

    let hash = git.commit(commit_message)?;
    let short = &hash[..std::cmp::min(8, hash.len())];

    println!(
        "  {} Committed {} — {}",
        "✓".green().bold(),
        short.cyan(),
        commit_message.lines().next().unwrap_or("")
    );

    Ok(())
}

/// Create a proposal instead of committing directly.
fn cmd_finish_propose(
    cwd: &Path,
    full: bool,
    strategy: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;

    let repo = Repository::open_from_dir(cwd)?;
    let specs = repo.list_specs()?;
    let committable: Vec<_> = specs.iter().filter(|s| s.is_committable()).collect();

    if committable.is_empty() {
        eprintln!("No completed specs to propose.");
        eprintln!("  {} Use `writ spec done <id>` first.", "→".dimmed());
        std::process::exit(1);
    }

    // Generate commit message
    let summary = repo.summary()?;
    let message = if full {
        summary.commit_message.clone()
    } else {
        let mut msg = summary.headline.clone();
        if committable.len() > 1 {
            msg = format!("{} ({} specs)", msg, committable.len());
        }
        msg
    };

    let spec_ids: Vec<String> = committable.iter().map(|s| s.id.clone()).collect();
    let proposal = repo.create_proposal(spec_ids, message, "cli".into(), strategy.into())?;

    println!();
    println!(
        "  {} Proposal {} created.",
        "✓".green().bold(),
        proposal.id.cyan()
    );
    println!("  Specs: {}", proposal.spec_ids.join(", "));
    println!(
        "  Message: {}",
        proposal.message.lines().next().unwrap_or("")
    );
    println!();
    println!("  {} Review: `writ finish --proposals`", "→".dimmed());
    println!(
        "  {} Accept: `writ finish --accept {}`",
        "→".dimmed(),
        proposal.id
    );

    Ok(())
}

/// List pending proposals.
fn cmd_finish_proposals(cwd: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;

    let repo = Repository::open_from_dir(cwd)?;
    let proposals = repo.list_proposals()?;
    let pending: Vec<_> = proposals.iter().filter(|p| p.is_pending()).collect();

    if pending.is_empty() {
        println!("No pending proposals.");
        println!(
            "  {} Use `writ finish --propose` to create one.",
            "→".dimmed()
        );
        return Ok(());
    }

    println!();
    println!("{}", "Pending proposals:".bold());
    for p in &pending {
        println!();
        println!("  {} {}", "ID:".dimmed(), p.id.cyan());
        println!("  {} {}", "Specs:".dimmed(), p.spec_ids.join(", "));
        println!(
            "  {} {}",
            "Message:".dimmed(),
            p.message.lines().next().unwrap_or("")
        );
        println!(
            "  {} {} ({})",
            "By:".dimmed(),
            p.proposed_by,
            p.created_at.format("%Y-%m-%d %H:%M")
        );
    }
    println!();
    println!("  {} Accept: `writ finish --accept <id>`", "→".dimmed());
    println!("  {} Reject: `writ finish --reject <id>`", "→".dimmed());

    Ok(())
}

/// Accept a proposal: commit and mark accepted.
fn cmd_finish_accept(
    cwd: &Path,
    proposal_id: &str,
    strategy: &str,
    strict: bool,
    no_check: bool,
    force: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;
    use writ_core::git_ops::Git2Ops;

    let repo = Repository::open_from_dir(cwd)?;
    finish_doctor_gate(&repo, force, false)?;
    let proposal = repo.accept_proposal(proposal_id)?;
    // Finding 37: the proposal's own strategy wins; the flag is the fallback.
    let strategy = if proposal.strategy.is_empty() {
        strategy
    } else {
        proposal.strategy.as_str()
    };
    let specs: Vec<Spec> = proposal
        .spec_ids
        .iter()
        .map(|id| repo.resolve_spec(id))
        .collect::<Result<_, _>>()?;

    // S.1/S.2: stage only the proposal specs' sealed content, never `git add .`.
    let git = Git2Ops::open(cwd)?;
    let opts = finish::CommitOptions {
        include_unsealed: false,
        strict,
        check: finish::resolve_check(&repo, no_check),
        force,
        receipt: None,
        notes: writ_core::notes::notes_enabled(repo.writ_dir()),
        worktrees: Default::default(),
        exit: 0,
    };
    let plan = repo.finish_plan(&proposal.spec_ids)?;
    print_finish_left_out(repo.root(), &plan, false);
    let made = finish::commit_specs(&repo, &git, &specs, strategy, &proposal.message, &opts)?;
    if made.is_empty() {
        println!("Nothing to commit — sealed content already matches HEAD.");
        return Ok(());
    }
    if let Some(last) = made.last() {
        if let Err(e) = repo.update_proposal_hash(proposal_id, &last.hash) {
            eprintln!(
                "{} could not record the commit on proposal {proposal_id}: {e}",
                "warning:".yellow().bold()
            );
        }
    }

    println!();
    println!(
        "  {} Proposal {} accepted ({strategy}).",
        "✓".green().bold(),
        proposal_id.cyan()
    );
    for c in &made {
        println!(
            "  {} Committed {} — {}",
            "✓".green().bold(),
            c.hash[..c.hash.len().min(8)].cyan(),
            c.message.lines().next().unwrap_or("")
        );
    }
    println!(
        "  {} {} spec(s) marked as committed.",
        "✓".green().bold(),
        proposal.spec_ids.len()
    );
    println!();
    if let Some(line) = finish::notes_push_line(&git, &made) {
        println!("{line}");
    }
    println!("  {} Run `git push` when ready.", "→".dimmed());

    Ok(())
}

/// Reject a proposal.
fn cmd_finish_reject(cwd: &Path, proposal_id: &str) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;

    let repo = Repository::open_from_dir(cwd)?;
    let _proposal = repo.reject_proposal(proposal_id)?;

    println!();
    println!(
        "  {} Proposal {} rejected.",
        "✗".red().bold(),
        proposal_id.cyan()
    );
    println!("  Specs remain completed — create a new proposal when ready.");

    Ok(())
}

/// Auto mode: commit without prompts, with safety rails from project config.
fn cmd_finish_auto(
    cwd: &PathBuf,
    strategy: &str,
    strict: bool,
    no_check: bool,
    force: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;
    use writ_core::config::ProjectConfig;
    use writ_core::git_ops::{Git2Ops, GitOps};

    let repo = Repository::open_from_dir(cwd)?;
    finish_doctor_gate(&repo, force, false)?;

    // Load auto config
    let project_config = ProjectConfig::load(repo.writ_dir()).unwrap_or_default();
    let auto_config = project_config.auto.clone().unwrap_or_default();

    // Safety: warn if targeting main/master
    let git = Git2Ops::open(cwd)?;
    if let Some(ref target_branch) = auto_config.branch {
        if target_branch == "main" || target_branch == "master" {
            eprintln!(
                "{}",
                "WARNING: auto mode targeting main/master branch. This is not recommended."
                    .yellow()
                    .bold()
            );
        }
        // Checkout target branch
        git.checkout_or_create_branch(target_branch)?;
    } else {
        // No branch configured — check current branch
        if let Ok(Some(ref branch)) = git.current_branch() {
            if branch == "main" || branch == "master" {
                eprintln!(
                    "{}",
                    "WARNING: auto mode on main/master. Set [auto] branch in config.toml."
                        .yellow()
                        .bold()
                );
            }
        }
    }

    // Safety: run verify command if configured
    if let Some(ref cmd) = auto_config.verify_command {
        eprintln!("Running verify command: {}", cmd);
        let output = std::process::Command::new("sh")
            .args(["-c", cmd])
            .current_dir(cwd)
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            eprintln!(
                "{}",
                "Auto-commit BLOCKED: verify command failed.".red().bold()
            );
            eprintln!("  Command: {}", cmd);
            eprintln!("  Exit code: {}", output.status);
            if !stderr.is_empty() {
                eprintln!("  stderr: {}", stderr.trim());
            }
            std::process::exit(1);
        }
        eprintln!("  {} Verify command passed.", "✓".green());
    }

    // Gather completed specs
    let specs = repo.list_specs()?;
    let committable: Vec<_> = specs.iter().filter(|s| s.is_committable()).collect();

    if committable.is_empty() {
        eprintln!("Auto mode: no completed specs to commit.");
        std::process::exit(0);
    }

    // Apply max_specs_per_commit batching
    let max_per_commit = auto_config.max_specs_per_commit.unwrap_or(u32::MAX) as usize;
    let batches: Vec<Vec<_>> = committable
        .chunks(max_per_commit)
        .map(|chunk| chunk.to_vec())
        .collect();

    let summary = repo.summary()?;
    let opts = finish::CommitOptions {
        include_unsealed: false,
        strict,
        check: finish::resolve_check(&repo, no_check),
        force,
        receipt: None,
        notes: writ_core::notes::notes_enabled(repo.writ_dir()),
        worktrees: Default::default(),
        exit: 0,
    };
    let mut total_committed = 0;

    // Finding 37: honor the strategy. `single` keeps the
    // max_specs_per_commit batching; per-spec and grouped split by
    // themselves.
    let runs: Vec<(Vec<Spec>, String)> = if strategy == "single" {
        batches
            .iter()
            .enumerate()
            .map(|(i, batch)| {
                let message = if batches.len() == 1 {
                    summary.headline.clone()
                } else {
                    format!("{} (batch {}/{})", summary.headline, i + 1, batches.len())
                };
                (batch.iter().map(|s| (*s).clone()).collect(), message)
            })
            .collect()
    } else {
        vec![(
            committable.iter().map(|s| (*s).clone()).collect(),
            summary.headline.clone(),
        )]
    };

    for (specs, message) in &runs {
        let ids: Vec<String> = specs.iter().map(|s| s.id.clone()).collect();
        let plan = repo.finish_plan(&ids)?;
        print_finish_left_out(repo.root(), &plan, false);
        let made = finish::commit_specs(&repo, &git, specs, strategy, message, &opts)?;
        for c in &made {
            total_committed += c.spec_ids.len();
            eprintln!(
                "  {} {} — {} ({} specs)",
                "✓".green(),
                &c.hash[..c.hash.len().min(8)],
                c.message.lines().next().unwrap_or(""),
                c.spec_ids.len()
            );

            // Log as security event (audit trail)
            let logger = writ_core::security::SecurityEventLogger::new(repo.writ_dir());
            let event = writ_core::security::SecurityEvent {
                timestamp: chrono::Utc::now(),
                severity: writ_core::security::Severity::Info,
                event_type: "auto_commit".to_string(),
                agent_id: None,
                details: format!(
                    "Auto-committed {} specs ({strategy}): {}",
                    c.spec_ids.len(),
                    c.hash
                ),
            };
            if let Err(e) = logger.emit_event(&event) {
                eprintln!(
                    "{} audit event not written: {e}",
                    "warning:".yellow().bold()
                );
            }
        }
    }

    // Notification
    let notify = auto_config.notify.as_deref().unwrap_or("log");
    match notify {
        "stdout" => {
            println!(
                "AUTO: committed {} spec(s) in {} batch(es).",
                total_committed,
                batches.len()
            );
        }
        "none" => {}
        _ => {
            // "log" is default — already logged via security events above
        }
    }

    Ok(())
}

fn cmd_restore(
    cwd: &Path,
    seal_id: &str,
    force: bool,
    paths: Option<&[String]>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    // Finding 244: a restore of named files asks only at a terminal; the
    // command names every file it writes, so a pasted line just runs.
    let ask = !force && (paths.is_none() || std::io::stdin().is_terminal());
    if ask {
        let short = &seal_id[..std::cmp::min(12, seal_id.len())];
        match paths {
            Some(p) => {
                eprintln!(
                    "warning: this will overwrite {} with its version in seal {short}",
                    p.join(", ")
                );
                eprintln!(
                    "  unsealed changes to those files will be lost; other files are not touched"
                );
            }
            None => {
                eprintln!(
                    "warning: this will overwrite your working directory to match seal {short}"
                );
                eprintln!("  any unsealed changes will be lost");
            }
        }
        eprint!("continue? [y/N] ");

        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            eprintln!("restore cancelled");
            return Ok(());
        }
    }

    let result = match paths {
        Some(p) => repo.restore_paths(seal_id, p)?,
        None => repo.restore(seal_id)?,
    };

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&result)?),
        _ if paths.is_some() => {
            let n = result.created.len() + result.modified.len();
            println!(
                "restored {n} of {} file(s) from seal {}; nothing else changed",
                result.total_files,
                &result.seal_id[..12]
            );
            for f in &result.created {
                println!("    + {f}");
            }
            for f in &result.modified {
                println!("    ~ {f}");
            }
        }
        _ => {
            println!("restored to seal {}", &result.seal_id[..12]);
            if !result.created.is_empty() {
                println!("  created: {} file(s)", result.created.len());
                for f in &result.created {
                    println!("    + {f}");
                }
            }
            if !result.modified.is_empty() {
                println!("  modified: {} file(s)", result.modified.len());
                for f in &result.modified {
                    println!("    ~ {f}");
                }
            }
            if !result.deleted.is_empty() {
                println!("  deleted: {} file(s)", result.deleted.len());
                for f in &result.deleted {
                    println!("    - {f}");
                }
            }
            println!("  total tracked: {} file(s)", result.total_files);
        }
    }

    Ok(())
}

fn cmd_show(
    cwd: &Path,
    seal_id: &str,
    show_diff: bool,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let seal = repo.get_seal(seal_id)?;

    match format {
        "json" | "json-compact" => {
            let compact = format == "json-compact";
            if show_diff {
                let diff = repo.diff_seal(seal_id)?;
                let combined = serde_json::json!({
                    "seal": seal,
                    "diff": diff,
                });
                if compact {
                    println!("{}", serde_json::to_string(&combined)?);
                } else {
                    println!("{}", serde_json::to_string_pretty(&combined)?);
                }
            } else if compact {
                println!("{}", serde_json::to_string(&seal)?);
            } else {
                println!("{}", serde_json::to_string_pretty(&seal)?);
            }
        }
        "brief" => {
            let spec_part = seal
                .spec_id
                .as_deref()
                .map(|s| format!(" spec:{s}"))
                .unwrap_or_default();
            println!(
                "{} {} {:?} {}{}",
                &seal.id[..12],
                seal.agent.id,
                seal.status,
                seal.summary,
                spec_part
            );
        }
        _ => {
            println!("{} {}", "seal".bold(), seal.id[..12].cyan());
            println!("  {} {}", "full id:".dimmed(), seal.id);
            println!(
                "  {} {} ({:?})",
                "agent:".dimmed(),
                seal.agent.id.cyan(),
                seal.agent.agent_type
            );
            println!(
                "  {} {}",
                "time:".dimmed(),
                seal.timestamp
                    .format("%Y-%m-%d %H:%M:%S UTC")
                    .to_string()
                    .dimmed()
            );
            if let Some(ref parent) = seal.parent {
                println!("  {} {}", "parent:".dimmed(), parent[..12].cyan());
            } else {
                println!(
                    "  {} {}",
                    "parent:".dimmed(),
                    "(none — initial seal)".dimmed()
                );
            }
            println!("  {} {}", "tree:".dimmed(), &seal.tree[..12]);
            if let Some(ref spec) = seal.spec_id {
                println!("  {} {}", "spec:".dimmed(), spec.cyan());
            }
            let status_str = format!("{:?}", seal.status);
            let status_colored = match seal.status {
                TaskStatus::Complete => status_str.green(),
                TaskStatus::InProgress => status_str.yellow(),
                TaskStatus::Blocked => status_str.red(),
            };
            println!("  {} {}", "status:".dimmed(), status_colored);
            for (label, value) in worktree_seal_lines(&seal) {
                println!("  {} {value}", format!("{label}:").dimmed());
            }
            if seal.verification.tests_passed.is_some()
                || seal.verification.tests_failed.is_some()
                || seal.verification.linted
            {
                print!("  {}:", "verified".dimmed());
                if let Some(p) = seal.verification.tests_passed {
                    print!(" {} passed", p.to_string().green());
                }
                if let Some(f) = seal.verification.tests_failed {
                    print!(" {} failed", f.to_string().red());
                }
                if seal.verification.linted {
                    print!(" {}", "linted".green());
                }
                println!();
            }
            println!("  {} {}", "summary:".dimmed(), seal.summary);
            println!("  {} {} file(s)", "changes:".dimmed(), seal.changes.len());
            for c in &seal.changes {
                let marker = match c.change_type {
                    ChangeType::Added => "+".green(),
                    ChangeType::Modified => "~".yellow(),
                    ChangeType::Deleted => "-".red(),
                };
                println!("    {marker} {}", c.path);
            }
            if !seal.warnings.is_empty() {
                println!("  {}:", "warnings".yellow());
                for w in &seal.warnings {
                    println!("    {} {w}", "!".yellow());
                }
            }

            if show_diff {
                let diff = repo.diff_seal(seal_id)?;
                println!();
                for file_diff in &diff.files {
                    if file_diff.is_binary {
                        println!(
                            "{} {} differs",
                            "Binary file".dimmed(),
                            file_diff.path.bold()
                        );
                        continue;
                    }
                    println!("{}", format!("--- a/{}", file_diff.path).bold());
                    println!("{}", format!("+++ b/{}", file_diff.path).bold());
                    for hunk in &file_diff.hunks {
                        println!(
                            "{}",
                            format!(
                                "@@ -{},{} +{},{} @@",
                                hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
                            )
                            .cyan()
                        );
                        for line in &hunk.lines {
                            match line.op {
                                LineOp::Add => {
                                    println!("{}", format!("+{}", line.content).green())
                                }
                                LineOp::Remove => {
                                    println!("{}", format!("-{}", line.content).red())
                                }
                                LineOp::Context => println!(" {}", line.content),
                            };
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_spec_update(
    cwd: &Path,
    id: &str,
    status: Option<String>,
    depends_on: Option<Vec<String>>,
    file_scope: Option<Vec<String>>,
    acceptance_criteria: Option<Vec<String>>,
    design_notes: Option<Vec<String>>,
    tech_stack: Option<Vec<String>>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let parsed_status = match status {
        Some(s) => Some(s.parse::<writ_core::spec::SpecStatus>()?),
        None => None,
    };

    let update = SpecUpdate {
        status: parsed_status,
        depends_on,
        file_scope,
        acceptance_criteria,
        design_notes,
        tech_stack,
    };

    let spec = repo.update_spec(id, update)?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&spec)?);
        }
        _ => {
            println!("spec updated: {}", spec.id);
            println!("  status:     {:?}", spec.status);
            if !spec.depends_on.is_empty() {
                println!("  depends on: {}", spec.depends_on.join(", "));
            }
            if !spec.file_scope.is_empty() {
                println!("  file scope: {}", spec.file_scope.join(", "));
            }
            if !spec.acceptance_criteria.is_empty() {
                println!("  criteria:   {}", spec.acceptance_criteria.join("; "));
            }
            if !spec.design_notes.is_empty() {
                println!("  notes:      {}", spec.design_notes.join("; "));
            }
            if !spec.tech_stack.is_empty() {
                println!("  tech stack: {}", spec.tech_stack.join(", "));
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_spec_add(
    cwd: &Path,
    summary: Option<&str>,
    id: Option<&str>,
    title: Option<&str>,
    description: &str,
    acceptance_criteria: Option<Vec<String>>,
    design_notes: Option<Vec<String>>,
    tech_stack: Option<Vec<String>>,
    agent: Option<&str>,
    claim: bool,
    scope: Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    use writ_core::repo::{generate_spec_id, slugify_title};

    let file_scope = normalize_scope_entries(&scope)?;

    let repo = Repository::open_from_dir(cwd)?;

    // Resolve ID and title from the various input forms:
    //   writ spec add "summary"                    → auto-ID from summary, title = summary
    //   writ spec add --id my-id --title "title"   → explicit ID and title
    //   writ spec add --id my-id                   → explicit ID, title = id
    let (spec_id, spec_title) = match (summary, id, title) {
        // Positional summary: auto-generate hash ID
        (Some(s), None, None) => (generate_spec_id(s), s.to_string()),
        (Some(s), None, Some(t)) => (generate_spec_id(s), t.to_string()),
        // Explicit --id provided
        (None, Some(i), Some(t)) => (i.to_string(), t.to_string()),
        (None, Some(i), None) => (i.to_string(), i.to_string()),
        // Both positional and --id (positional wins as summary, --id as ID)
        (Some(_), Some(i), Some(t)) => (i.to_string(), t.to_string()),
        (Some(s), Some(i), None) => (i.to_string(), s.to_string()),
        // Nothing provided
        (None, None, _) => {
            eprintln!("error: provide a task summary or use --id and --title");
            eprintln!("  usage: writ spec add \"brief task description\"");
            eprintln!("     or: writ spec add --id my-id --title \"My task\"");
            std::process::exit(1);
        }
    };

    let slug = slugify_title(&spec_title);
    let mut spec = Spec::with_slug(
        spec_id.clone(),
        slug,
        spec_title.clone(),
        description.to_string(),
    );
    if let Some(ac) = acceptance_criteria {
        spec.acceptance_criteria = ac;
    }
    if let Some(dn) = design_notes {
        spec.design_notes = dn;
    }
    if let Some(ts) = tech_stack {
        spec.tech_stack = ts;
    }
    spec.file_scope = file_scope;
    let creator = resolve_agent(agent, cwd);
    // Finding 84: `--id X --claim` is idempotent for the agent that already
    // holds X open, so doctor's fixes can each carry their own spec add and
    // be pasted in any order.
    if id.is_some() && claim {
        if let Ok(existing) = repo.load_spec(&spec_id) {
            let open = existing.status != writ_core::spec::SpecStatus::Complete
                && !matches!(
                    existing.lifecycle_state,
                    writ_core::spec::LifecycleState::Cancelled
                        | writ_core::spec::LifecycleState::Completed
                        | writ_core::spec::LifecycleState::Archived
                );
            if open && existing.claimed_by.as_deref() == Some(creator.as_str()) {
                println!("spec {spec_id} already exists, claimed by you ({creator})");
                return Ok(());
            }
        }
    }
    spec.created_by = Some(creator.clone());
    repo.add_spec(&spec)?;

    // S.3: never auto-claim. `--claim` claims for the resolved identity.
    if claim {
        repo.spec_claim(&spec_id, &creator)?;
    }

    println!("spec added: {spec_id}");
    println!("  title: {spec_title}");
    if claim {
        println!("  claimed by: {creator}");
    }
    if !spec.acceptance_criteria.is_empty() {
        println!("  criteria:   {}", spec.acceptance_criteria.join("; "));
    }
    if !spec.design_notes.is_empty() {
        println!("  notes:      {}", spec.design_notes.join("; "));
    }
    if !spec.tech_stack.is_empty() {
        println!("  tech stack: {}", spec.tech_stack.join(", "));
    }
    if !spec.file_scope.is_empty() {
        println!("  scope:      {}", spec.file_scope.join(", "));
    }
    Ok(())
}

/// Validate `--scope` entries: comma-separated or repeated (finding 66),
/// repo-relative, no `..`, `./` prefix dropped.
fn normalize_scope_entries(entries: &[String]) -> Result<Vec<String>, WritError> {
    seal_scope::split_scope_entries(entries)
        .iter()
        .map(|raw| {
            let entry = raw.trim().trim_start_matches("./");
            let escapes = entry.split('/').any(|part| part == "..");
            if entry.is_empty() || entry.starts_with('/') || escapes {
                return Err(WritError::InvalidInput(format!(
                    "--scope '{raw}' must be a path or glob relative to the project root"
                )));
            }
            Ok(entry.to_string())
        })
        .collect()
}

fn cmd_spec_status(
    cwd: &Path,
    state_filter: Option<&str>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use writ_core::spec::LifecycleState;

    let repo = Repository::open_from_dir(cwd)?;
    let mut specs = repo.list_specs()?;

    // Filter by lifecycle state if requested.
    if let Some(state) = state_filter {
        let target = match state.to_lowercase().as_str() {
            "active" => LifecycleState::Active,
            "stale" => LifecycleState::Stale,
            "completed" => LifecycleState::Completed,
            "cancelled" => LifecycleState::Cancelled,
            "archived" => LifecycleState::Archived,
            other => {
                return Err(format!(
                    "unknown lifecycle state: '{}'. Valid: active, stale, completed, cancelled, archived",
                    other
                ).into());
            }
        };
        specs.retain(|s| s.lifecycle_state == target);
    }

    if format == "json" || format == "json-compact" {
        if let Some(formatter) = make_formatter(format, cwd) {
            println!("{}", formatter.format_spec_list(&specs)?);
        }
        return Ok(());
    }

    if specs.is_empty() {
        if let Some(state) = state_filter {
            println!("no specs with lifecycle state '{state}'");
        } else {
            println!("no specs registered");
        }
        return Ok(());
    }

    for spec in &specs {
        let status_marker = match spec.status {
            writ_core::spec::SpecStatus::Pending => "  ",
            writ_core::spec::SpecStatus::InProgress => "> ",
            writ_core::spec::SpecStatus::Complete => "v ",
            writ_core::spec::SpecStatus::Blocked => "x ",
        };
        let seal_count = spec.sealed_by.len();
        let lifecycle = format!("{:?}", spec.lifecycle_state);
        let slug_display = if spec.slug.is_empty() {
            &spec.id
        } else {
            &spec.slug
        };
        println!(
            "  {status_marker}{}  {}  {:?}  [{lifecycle}]  ({seal_count} seal(s))",
            spec.id.cyan(),
            slug_display.dimmed(),
            spec.status
        );
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_spec_done(
    cwd: &Path,
    id: Option<&str>,
    summary: Option<String>,
    agent: Option<&str>,
    paths: Option<Vec<String>>,
    no_seal: bool,
    force: bool,
    allow_removals: Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    use colored::Colorize;

    let mut repo = Repository::open_from_dir(cwd)?;
    repo.enable_survival_checks();
    repo.set_allow_own_line_removal(force);
    repo.set_allow_removal_paths(allow_removals.clone());

    // SK.3b: Auto-scope spec ID. If an agent identity is available,
    // use resolve_spec_for_agent to find their claimed spec. Otherwise
    // fall back to the legacy "find any active spec" behavior for humans.
    let spec_id = match id {
        Some(id) => {
            let spec = repo.resolve_spec(id)?;
            spec.id
        }
        None => {
            // Try agent-scoped resolution first.
            let agent_id = resolve_agent(agent, cwd);

            if agent_id != "human" {
                match repo.resolve_spec_for_agent(None, &agent_id) {
                    Ok(id) => {
                        let spec = repo.load_spec(&id)?;
                        println!("Auto-detected spec: {} \"{}\"", id, spec.title);
                        id
                    }
                    Err(e) => {
                        // Ruling 157 (3): the agent's one unclaimed open
                        // spec that it created is claimed by `spec done`,
                        // the rule its first seal already follows (finding 87).
                        let created = unclaimed_specs_created_by(&repo, &agent_id)?;
                        if created.len() == 1 {
                            repo.spec_claim(&created[0], &agent_id)?;
                            eprintln!(
                                "{} claimed spec {} (you created it) to close it",
                                "note:".cyan().bold(),
                                created[0]
                            );
                            return cmd_spec_done(
                                cwd,
                                Some(&created[0]),
                                summary,
                                Some(&agent_id),
                                paths,
                                no_seal,
                                force,
                                allow_removals,
                            );
                        }
                        // Finding 124: the agent's spec was committed by a
                        // finish under it. Nothing to close; keep the summary.
                        if let Some(c) = committed_spec_of(&repo, &agent_id, None) {
                            return spec_done_after_commit(
                                &repo,
                                &c,
                                &agent_id,
                                summary.as_deref(),
                            );
                        }
                        eprintln!("error: {}", e);
                        std::process::exit(1);
                    }
                }
            } else {
                // Human fallback — find any active spec.
                let specs = repo.list_specs()?;
                let active: Vec<_> = specs
                    .iter()
                    .filter(|s| {
                        matches!(
                            s.status,
                            writ_core::spec::SpecStatus::InProgress
                                | writ_core::spec::SpecStatus::Pending
                        )
                    })
                    .collect();

                match active.len() {
                    0 => {
                        eprintln!("error: no active specs to complete.");
                        eprintln!("hint: use `writ spec add` to create a spec first.");
                        std::process::exit(1);
                    }
                    1 => {
                        let id = active[0].id.clone();
                        println!("Auto-detected active spec: {} \"{}\"", id, active[0].title);
                        id
                    }
                    n => {
                        eprintln!("error: {} active specs found. Please specify which one:", n);
                        for s in &active {
                            eprintln!("  writ spec done {} -s \"summary\"", s.id);
                        }
                        std::process::exit(1);
                    }
                }
            }
        }
    };

    // Final seal under the resolved identity (S.3: one resolver). The
    // seal is never attributed to the claim holder on the caller's behalf;
    // sealing someone else's claim warns or is rejected (S.1).
    let agent_id = resolve_agent(agent, cwd);
    let spec_id = repo.resolve_spec(&spec_id)?.id;
    let seal_summary = summary
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            repo.resolve_spec(&spec_id)
                .map(|s| s.title)
                .unwrap_or_default()
        });

    let seal_agent = AgentIdentity {
        id: agent_id.to_string(),
        agent_type: if agent_id == "human" {
            AgentType::Human
        } else {
            AgentType::Agent
        },
    };
    let outcome = repo.spec_done(seal_agent, summary, &spec_id, paths.as_deref(), no_seal)?;
    // Ruling 181 (2): the survival check spec done ran, and its time.
    if let Some((checked, specs, ms)) = outcome.survival {
        println!(
            "  {} {checked} sealed line(s) of your {specs} spec(s) are on disk ({ms} ms)",
            "survival:".dimmed()
        );
    }
    if let Some(ref warning) = outcome.claim_warning {
        println!("{} {}", "warning:".yellow().bold(), warning);
    }
    if let Some(seal) = report_final_seal(
        outcome.final_seal,
        &spec_id,
        &seal_summary,
        &agent_id,
        paths.is_some(),
    ) {
        println!(
            "{} {} final seal, {} file(s)",
            "sealed".green().bold(),
            seal.id[..12].cyan(),
            seal.changes.len()
        );
        for c in &seal.changes {
            println!("    {}", c.path);
        }
    }
    let spec = outcome.spec;

    let seal_count = spec.sealed_by.len();

    println!();
    println!(
        "  {} Spec \"{}\" marked as done.",
        "✓".green().bold(),
        spec.title
    );
    if let Some(ref s) = spec.completion_summary {
        println!("  Summary: {}", s);
    }
    println!("  Seals: {}", seal_count);
    println!();
    println!(
        "  {} Run `writ status` to see all completed specs.",
        "→".dimmed()
    );
    println!(
        "  {} Run `writ finish` to commit completed work to git.",
        "→".dimmed()
    );

    Ok(())
}

/// Print what the final seal of `writ spec done` did (S.1) and return the
/// seal, if one was written. Left-out files are listed with the command
/// that seals them.
fn report_final_seal(
    outcome: writ_core::repo::FinalSeal,
    spec_id: &str,
    summary: &str,
    agent_id: &str,
    explicit_paths: bool,
) -> Option<writ_core::seal::Seal> {
    use writ_core::repo::FinalSeal;
    match outcome {
        FinalSeal::Sealed { seal, scope } => {
            if let Some(scope) = scope {
                print_left_out(&scope, spec_id, summary, agent_id, true);
            }
            Some(seal)
        }
        FinalSeal::Skipped => {
            println!("  Closing without a final seal (--no-seal).");
            None
        }
        FinalSeal::NothingPending if explicit_paths => {
            println!("  Nothing pending in the given paths; closing without a final seal.");
            None
        }
        FinalSeal::NothingPending => {
            println!("  Nothing pending for this spec; closing without a final seal.");
            None
        }
        FinalSeal::NothingInScope { scope } => {
            print_nothing_in_scope(spec_id, &scope, summary, agent_id, true);
            println!("  Closing without a final seal; the files above stay pending.");
            None
        }
    }
}

fn cmd_spec_cancel(cwd: &Path, id: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    repo.cancel_spec(id)?;
    println!("spec '{}' cancelled", id);
    Ok(())
}

fn cmd_spec_complete(cwd: &Path, id: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let spec = repo.resolve_spec(id)?;
    let resolved_id = spec.id.clone();
    repo.complete_spec(&resolved_id)?;
    println!("spec '{}' lifecycle completed", resolved_id);
    Ok(())
}

fn cmd_spec_reopen(cwd: &Path, id: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    // Load spec for display info before reopening.
    let spec = repo.resolve_spec(id)?;
    let resolved_id = spec.id.clone();
    let title = spec.title.clone();
    let seal_count = spec.sealed_by.len();

    repo.reopen_spec(&resolved_id)?;

    println!("Spec {} \"{}\" reopened.", id, title);
    println!("Status: completed → active");
    println!("Any agent can now claim and continue this spec.");
    println!();
    println!(
        "Previous work preserved in seal chain ({} seals).",
        seal_count
    );

    Ok(())
}

fn cmd_spec_claim(
    cwd: &Path,
    id: &str,
    agent: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let spec = repo.resolve_spec(id)?;
    let resolved_id = spec.id.clone();
    let agent_id = resolve_agent(agent, cwd);
    repo.spec_claim(&resolved_id, &agent_id)?;
    println!("Claimed spec '{}' for agent '{}'.", resolved_id, agent_id);
    Ok(())
}

fn cmd_spec_release(
    cwd: &Path,
    id: &str,
    agent: Option<&str>,
    stale: bool,
    force: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let resolved_id = repo.resolve_spec(id)?.id;
    let agent_id = resolve_agent(agent, cwd);
    let released = if stale {
        repo.spec_release_stale(&resolved_id, &agent_id)?
    } else {
        repo.spec_release(&resolved_id, &agent_id, force)?
    };
    match released {
        Some(previous) if previous == agent_id => {
            println!("Released spec '{resolved_id}' (was claimed by '{previous}').")
        }
        Some(previous) if stale => println!(
            "Released spec '{resolved_id}' from '{previous}': its holder is gone (--stale by '{agent_id}')."
        ),
        Some(previous) => {
            println!("Released spec '{resolved_id}' from '{previous}' (--force by '{agent_id}').")
        }
        // Finding 114: a second verbatim `--stale` run (two agents acting
        // on the same finding seconds apart) exits 0 and says so.
        None => println!(
            "Spec '{resolved_id}' is not claimed: claim already released; nothing to do."
        ),
    }
    Ok(())
}

fn cmd_spec_assign(
    cwd: &Path,
    id: &str,
    workspace: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let spec = repo.resolve_spec(id)?;
    let resolved_id = spec.id.clone();
    let old_ws = spec.workspace.as_deref().unwrap_or("(global)");

    repo.assign_spec_to_workspace(&resolved_id, workspace)?;

    println!(
        "Spec {} \"{}\" assigned to workspace '{}'.",
        resolved_id, spec.title, workspace
    );
    if old_ws != "(global)" && old_ws != workspace {
        println!("  (was: '{}')", old_ws);
    }

    Ok(())
}

fn cmd_spec_unassign(cwd: &Path, id: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let spec = repo.resolve_spec(id)?;
    let resolved_id = spec.id.clone();

    if spec.workspace.is_none() {
        println!(
            "Spec {} \"{}\" is already globally visible.",
            resolved_id, spec.title
        );
        return Ok(());
    }

    let old_ws = spec.workspace.as_deref().unwrap_or("unknown");
    repo.unassign_spec_from_workspace(&resolved_id)?;

    println!(
        "Spec {} \"{}\" unassigned from workspace '{}'. Now globally visible.",
        resolved_id, spec.title, old_ws
    );

    Ok(())
}

fn cmd_converge(
    cwd: &Path,
    left_spec: &str,
    right_spec: &str,
    format: &str,
    apply: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    // S.5: Resolve spec inputs via slug/prefix
    let left_resolved = repo.resolve_spec(left_spec)?;
    let right_resolved = repo.resolve_spec(right_spec)?;
    let report = repo.converge(&left_resolved.id, &right_resolved.id)?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "json-compact" => {
            println!("{}", serde_json::to_string(&report)?);
        }
        "brief" => {
            let status = if report.is_clean {
                "clean".green().to_string()
            } else {
                "conflict".red().to_string()
            };
            println!(
                "{} + {} = {} (auto:{} conflicts:{} left:{} right:{})",
                report.left_spec.cyan(),
                report.right_spec.cyan(),
                status,
                report.auto_merged.len().to_string().green(),
                report.conflicts.len().to_string().red(),
                report.left_only.len(),
                report.right_only.len(),
            );
        }
        _ => {
            println!(
                "{} {} + {}",
                "convergence:".bold(),
                report.left_spec.cyan(),
                report.right_spec.cyan()
            );

            if let Some(ref base) = report.base_seal_id {
                println!(
                    "  base: seal {}",
                    base[..12.min(base.len())].yellow().bold()
                );
            } else {
                println!("  base: {}", "(empty state)".dimmed());
            }
            println!();

            if !report.auto_merged.is_empty() {
                println!(
                    "  {} ({} file(s)):",
                    "auto-merged".green(),
                    report.auto_merged.len()
                );
                for m in &report.auto_merged {
                    println!("    {} {}", "~".green(), m.path);
                }
                println!();
            }

            if !report.left_only.is_empty() {
                println!(
                    "  {} ({} file(s)):",
                    "left only".cyan(),
                    report.left_only.len()
                );
                for p in &report.left_only {
                    println!("    {} {p}", "~".cyan());
                }
                println!();
            }

            if !report.right_only.is_empty() {
                println!(
                    "  {} ({} file(s)):",
                    "right only".cyan(),
                    report.right_only.len()
                );
                for p in &report.right_only {
                    println!("    {} {p}", "~".cyan());
                }
                println!();
            }

            if !report.conflicts.is_empty() {
                println!(
                    "  {} ({} file(s)):",
                    "conflicts".red().bold(),
                    report.conflicts.len()
                );
                for c in &report.conflicts {
                    println!("    {}:", c.path.red());
                    for (i, region) in c.regions.iter().enumerate() {
                        println!(
                            "      region {} (line {}):",
                            i + 1,
                            region.base_start.to_string().dimmed()
                        );
                        if !region.base_lines.is_empty() {
                            for bl in &region.base_lines {
                                println!("        {}  {bl}", "base:".dimmed());
                            }
                        }
                        for ll in &region.left_lines {
                            println!("        {}  {ll}", "left:".cyan());
                        }
                        for rl in &region.right_lines {
                            println!("        {} {rl}", "right:".cyan());
                        }
                    }
                }
                println!();
            }

            if report.is_clean {
                println!("  result: {}", "clean".green().bold());
                if !apply {
                    println!("  run with {} to write merged files", "--apply".cyan());
                }
            } else {
                println!(
                    "  result: {} conflict(s) — resolve before applying",
                    report.conflicts.len().to_string().red().bold()
                );
            }
        }
    }

    if apply {
        if !report.is_clean {
            eprintln!(
                "{} cannot {} with unresolved conflicts",
                "error:".red().bold(),
                "--apply".cyan()
            );
            eprintln!("  use JSON output to inspect conflicts and resolve programmatically");
            std::process::exit(1);
        }
        repo.apply_convergence(&report, &[])?;
        if format != "json" {
            println!(
                "\n  {} merged files written to working directory",
                "applied —".green().bold()
            );
            println!(
                "  seal with {} to capture the converged state",
                "writ seal".cyan()
            );
        }
    }

    Ok(())
}

fn cmd_converge_all(
    cwd: &Path,
    format: &str,
    apply: bool,
    dry_run: bool,
    strategy_str: &str,
    auto_resolve: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let strategy = match strategy_str {
        "escalate" => writ_core::convergence::ConvergeStrategy::Escalate,
        "most-recent" => {
            eprintln!("warning: 'most-recent' strategy is deprecated and will be removed; use 'escalate' instead");
            #[allow(deprecated)]
            writ_core::convergence::ConvergeStrategy::MostRecent
        }
        "manual" => writ_core::convergence::ConvergeStrategy::Manual,
        "orchestrator" => writ_core::convergence::ConvergeStrategy::Orchestrator,
        other => {
            return Err(format!(
                "unknown strategy '{}' (use 'escalate', 'manual', or 'orchestrator')",
                other
            )
            .into());
        }
    };

    let repo = Repository::open_from_dir(cwd)?;

    // Capture pre-convergence risk for delta reporting.
    let pre_risk = {
        let ctx = repo.context(
            writ_core::context::ContextScope::Full,
            50,
            &writ_core::context::ContextFilter::default(),
        )?;
        ctx.integration_risk.clone()
    };

    // Dry run: run without apply, then show the report.
    let effective_apply = apply && !dry_run;

    let spinner = if format != "json" && format != "json-compact" {
        Some(make_spinner("converging branches..."))
    } else {
        None
    };

    let report = repo.converge_all(strategy, effective_apply)?;

    if let Some(sp) = spinner {
        sp.finish_and_clear();
    }

    if report.merges.is_empty() {
        match format {
            "json" => println!("{}", serde_json::to_string_pretty(&report)?),
            "json-compact" => println!("{}", serde_json::to_string(&report)?),
            _ => println!("No diverged branches — nothing to converge."),
        }
        return Ok(());
    }

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "json-compact" => {
            println!("{}", serde_json::to_string(&report)?);
        }
        _ => {
            println!(
                "{} {} branch(es), strategy: {}",
                "converge-all:".bold(),
                report.merge_order.len(),
                report.strategy.cyan(),
            );
            println!("  base: spec '{}'", report.base_spec.cyan());
            println!("  merging: {}", report.merge_order.join(", ").cyan());
            println!();

            if dry_run {
                println!(
                    "  {} showing merge plan without applying:",
                    "DRY RUN —".yellow().bold()
                );
                println!();
            }

            for step in &report.merges {
                println!(
                    "  {} {} {} {} {}",
                    "---".dimmed(),
                    step.left_spec.cyan(),
                    "<-".dimmed(),
                    step.right_spec.cyan(),
                    "---".dimmed()
                );
                if let Some(ref err) = step.error {
                    println!("    {} {err}", "ERROR:".red().bold());
                } else {
                    let clean_display = if step.clean {
                        "true".green()
                    } else {
                        "false".yellow()
                    };
                    println!("    clean: {clean_display}");
                    println!(
                        "    auto-merged: {}, left-only: {}, right-only: {}, conflicts: {}",
                        step.auto_merged.to_string().green(),
                        step.left_only,
                        step.right_only,
                        if step.conflicts > 0 {
                            step.conflicts.to_string().red()
                        } else {
                            step.conflicts.to_string().green()
                        },
                    );
                    if !step.conflict_files.is_empty() {
                        for path in &step.conflict_files {
                            println!("      {} {}", "CONFLICT:".red().bold(), path.red());
                        }
                    }
                    for res in &step.resolutions {
                        println!(
                            "      {} {} (strategy: {}, chose: {})",
                            "resolved:".green(),
                            res.path,
                            res.strategy,
                            res.chosen_spec.as_deref().unwrap_or("n/a"),
                        );
                    }
                    if effective_apply && step.clean {
                        println!("    {}", "applied".green().bold());
                    }
                }
                println!();
            }

            if !report.warnings.is_empty() {
                println!("  {}:", "WARNINGS".yellow().bold());
                for w in &report.warnings {
                    println!("    {} {w}", "-".yellow());
                }
                println!();
            }

            println!(
                "  {} {} branch(es) processed, {} auto-merged file(s), {} conflict(s), {} resolved",
                "SUMMARY:".bold(),
                report.merge_order.len(),
                report.total_auto_merged.to_string().green(),
                if report.total_conflicts > 0 {
                    report.total_conflicts.to_string().red()
                } else {
                    report.total_conflicts.to_string().green()
                },
                report.total_resolutions,
            );
            if report.degraded {
                println!(
                    "  {} DEGRADED — most-recent strategy discarded content; review quality report",
                    "STATUS:".red().bold()
                );
            }
            if !report.escalations.is_empty() {
                println!(
                    "  {} {} conflict(s) require review",
                    "ESCALATIONS:".red().bold(),
                    report.escalations.len()
                );
                for esc in &report.escalations {
                    let conf_info = esc
                        .suggestion_confidence
                        .map(|c| format!(" [confidence: {:.0}%]", c * 100.0))
                        .unwrap_or_default();
                    println!(
                        "    {} {}: {}{}",
                        "✗".red(),
                        esc.file_path.red(),
                        esc.reason,
                        conf_info.dimmed()
                    );
                }

                // Guided next steps for escalated conflicts.
                println!();
                println!("  {}:", "NEXT STEPS".bold());
                println!(
                    "    1. Review {} escalated file(s):",
                    report.escalations.len()
                );
                for esc in &report.escalations {
                    println!(
                        "       {}",
                        format!("writ resolve {} --accept best", esc.file_path).cyan()
                    );
                }
                let min_conf = repo
                    .settings()
                    .convergence
                    .auto_resolve_min_confidence
                    .unwrap_or(0.85);
                println!(
                    "    2. Or auto-resolve all above {:.0}% confidence:",
                    min_conf * 100.0
                );
                println!(
                    "       {}",
                    "writ converge-all --apply --auto-resolve".cyan()
                );
                println!("    3. After resolving, seal the result:");
                println!(
                    "       {}",
                    format!(
                        "writ seal -s \"converged {} branch(es)\" --agent <your-id>",
                        report.merge_order.len()
                    )
                    .cyan()
                );
            }

            if let Some(ref qr) = report.quality_report {
                println!();
                let score_colored = if qr.quality_score >= 80 {
                    format!("{}/100", qr.quality_score).green()
                } else if qr.quality_score >= 50 {
                    format!("{}/100", qr.quality_score).yellow()
                } else {
                    format!("{}/100", qr.quality_score).red()
                };
                println!("  {} (score: {})", "QUALITY REPORT".bold(), score_colored);
                println!("    {}", qr.summary);
                if qr.min_confidence < 1.0 {
                    println!(
                        "    confidence: min={}% avg={}%",
                        (qr.min_confidence * 100.0).round() as u32,
                        (qr.avg_confidence * 100.0).round() as u32,
                    );
                }
                if !qr.file_decisions.is_empty() {
                    println!();
                    println!("    {}:", "File decisions".bold());
                    for d in &qr.file_decisions {
                        let spec_info = d.chosen_spec.as_deref().unwrap_or("-");
                        println!(
                            "      {:30} {:18} {:4} lines  (spec: {})",
                            d.path, d.decision, d.chosen_lines, spec_info,
                        );
                        for alt in &d.alternatives {
                            println!(
                                "        {} {} ({} lines) — {}",
                                "discarded:".dimmed(),
                                alt.spec,
                                alt.lines,
                                alt.reason,
                            );
                        }
                    }
                }
                if !qr.consistency_checks.is_empty() {
                    println!();
                    println!("    {}:", "Consistency checks".bold());
                    for c in &qr.consistency_checks {
                        let status = if c.consistent {
                            "PASS".green()
                        } else {
                            "FAIL".red()
                        };
                        println!("      {} {}", status, c.metric);
                        if let Some(ref w) = c.warning {
                            println!("        {}", w.yellow());
                        }
                    }
                }
            }

            if dry_run {
                println!("  {}", "(dry run — no changes applied)".dimmed());
                println!(
                    "  Run with --apply to merge: {}",
                    format!("writ converge-all --apply --strategy {strategy_str}").cyan()
                );
            } else if effective_apply {
                // Post-convergence risk re-evaluation.
                let post_risk = {
                    let ctx = repo.context(
                        writ_core::context::ContextScope::Full,
                        50,
                        &writ_core::context::ContextFilter::default(),
                    )?;
                    ctx.integration_risk.clone()
                };

                let pre_score = pre_risk.score;
                let post_score = post_risk.score;
                let pre_level = pre_risk.level.as_str();
                let post_level = post_risk.level.as_str();

                println!();
                println!(
                    "  {} {} ({}) -> {} ({})",
                    "INTEGRATION RISK:".bold(),
                    color_risk_level(pre_level),
                    pre_score,
                    color_risk_level(post_level),
                    post_score,
                );
                if post_score < pre_score {
                    println!(
                        "    {} Risk reduced by {} points",
                        "↓".green(),
                        pre_score - post_score
                    );
                } else if post_score == 0 {
                    println!(
                        "    {}",
                        "All clear — no remaining integration risk".green()
                    );
                }

                println!();
                println!(
                    "  {} Run {} to commit the converged result.",
                    "All merges applied.".green().bold(),
                    "`writ finish`".cyan().bold()
                );
            } else {
                println!(
                    "  Run with --apply to merge: {}",
                    format!("writ converge-all --apply --strategy {strategy_str}").cyan()
                );
            }
        }
    }

    // Auto-resolve: apply highest-confidence suggestions for escalated conflicts.
    let auto_resolve_enabled =
        auto_resolve || repo.settings().convergence.auto_resolve.unwrap_or(false);

    if auto_resolve_enabled && effective_apply && !report.escalations.is_empty() {
        let min_conf = repo
            .settings()
            .convergence
            .auto_resolve_min_confidence
            .unwrap_or(0.85);

        let writ_dir = writ_core::locate::store_for(&cwd);
        let logger = writ_core::security::SecurityEventLogger::new(&writ_dir);

        let mut resolved_count = 0usize;
        let mut remaining_escalations = Vec::new();

        for esc in &report.escalations {
            if let (Some(content), Some(conf)) = (&esc.suggested_content, esc.suggestion_confidence)
            {
                if conf >= min_conf {
                    let file_path = cwd.join(&esc.file_path);
                    if let Some(parent) = file_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&file_path, content)?;
                    resolved_count += 1;

                    let _ = logger.emit_convergence_event(
                        "convergence_auto_resolved",
                        writ_core::security::Severity::Info,
                        &format!(
                            "auto-resolved '{}' (confidence: {:.0}%, action: {})",
                            esc.file_path,
                            conf * 100.0,
                            esc.recommended_action
                        ),
                    );

                    if format != "json" {
                        println!(
                            "  {} {} {} (confidence: {:.0}%)",
                            "AUTO-RESOLVED:".green().bold(),
                            "✓".green(),
                            esc.file_path,
                            conf * 100.0
                        );
                    }
                } else {
                    remaining_escalations.push(esc.clone());
                }
            } else {
                remaining_escalations.push(esc.clone());
            }
        }

        // Save unresolved escalations for `writ resolve`.
        if !remaining_escalations.is_empty() {
            let pending_dir = writ_dir.join("convergence");
            std::fs::create_dir_all(&pending_dir)?;
            let pending_path = pending_dir.join("pending.json");
            let json = serde_json::to_string_pretty(&remaining_escalations)?;
            std::fs::write(&pending_path, json)?;

            if format != "json" {
                println!(
                    "  {} {} escalation(s) saved for {}",
                    "PENDING:".yellow().bold(),
                    remaining_escalations.len(),
                    "`writ resolve`".cyan()
                );
            }
        } else {
            // Clean up pending file if all resolved.
            let pending_path = writ_dir.join("convergence/pending.json");
            let _ = std::fs::remove_file(&pending_path);
        }

        if format != "json" && resolved_count > 0 {
            println!(
                "  {} {} file(s) auto-resolved above {:.0}% confidence",
                "SUMMARY:".bold(),
                resolved_count,
                min_conf * 100.0
            );
        }
    } else if effective_apply && !report.escalations.is_empty() {
        // Not auto-resolving — save all escalations for `writ resolve`.
        let writ_dir = writ_core::locate::store_for(&cwd);
        let pending_dir = writ_dir.join("convergence");
        std::fs::create_dir_all(&pending_dir)?;
        let pending_path = pending_dir.join("pending.json");
        let json = serde_json::to_string_pretty(&report.escalations)?;
        std::fs::write(&pending_path, json)?;
    }

    Ok(())
}

// -------------------------------------------------------------------
// Converge Workspaces command
// -------------------------------------------------------------------

fn cmd_converge_workspaces(
    cwd: &Path,
    workspaces: &[String],
    format: &str,
    strategy: &str,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    if workspaces.is_empty() {
        // If no workspaces specified, auto-detect all non-main workspaces.
        let all_ws = repo.list_workspaces()?;
        let non_main: Vec<String> = all_ws
            .iter()
            .filter(|ws| !ws.is_main)
            .map(|ws| ws.name.clone())
            .collect();

        if non_main.is_empty() {
            if format == "json" {
                println!(
                    "{{\"status\":\"no_workspaces\",\"message\":\"No non-main workspaces found\"}}"
                );
            } else {
                println!("No non-main workspaces found to converge.");
            }
            return Ok(());
        }

        let report = repo.converge_workspaces(&non_main, strategy, dry_run)?;
        print_converge_workspaces_report(&report, format, dry_run);
        return Ok(());
    }

    let report = repo.converge_workspaces(workspaces, strategy, dry_run)?;
    print_converge_workspaces_report(&report, format, dry_run);
    Ok(())
}

fn print_converge_workspaces_report(
    report: &writ_core::convergence::ConvergeAllReport,
    format: &str,
    dry_run: bool,
) {
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(report).unwrap_or_default()
        );
        return;
    }

    // Human-readable output.
    use colored::Colorize;

    let prefix = if dry_run { "[dry-run] " } else { "" };

    println!(
        "{}workspace convergence: {} workspace(s) into main",
        prefix,
        report.merge_order.len()
    );
    println!(
        "  strategy: {}, clean: {}, applied: {}",
        report.strategy.cyan(),
        if report.is_clean {
            "yes".green().to_string()
        } else {
            "no".red().to_string()
        },
        report.applied
    );

    if !report.merges.is_empty() {
        println!("\n  merge steps:");
        for step in &report.merges {
            let status = if step.clean {
                "clean".green().to_string()
            } else {
                "conflicts".red().to_string()
            };
            println!(
                "    {} <- {}: {} auto-merged, {} conflicts [{}]",
                step.left_spec, step.right_spec, step.auto_merged, step.conflicts, status
            );
            if let Some(ref err) = step.error {
                println!("      error: {}", err.red());
            }
        }
    }

    if !report.files_changed.is_empty() {
        println!("\n  files changed: {}", report.files_changed.len());
        for f in &report.files_changed {
            println!("    {}", f);
        }
    }

    if !report.warnings.is_empty() {
        println!("\n  warnings:");
        for w in &report.warnings {
            println!("    {}", w.yellow());
        }
    }

    if !report.escalations.is_empty() {
        println!("\n  escalations: {}", report.escalations.len());
        for esc in &report.escalations {
            println!("    {}: {}", esc.file_path, esc.reason);
        }
    }

    if report.applied {
        println!(
            "\n  {}",
            "Changes applied to main workspace. Seal the result with:".green()
        );
        println!(
            "    writ seal -s \"converged {} workspace(s)\" --agent convergence-bot",
            report.merge_order.len()
        );
    }
}

// -------------------------------------------------------------------
// Resolve command
// -------------------------------------------------------------------

fn cmd_resolve(
    cwd: &Path,
    file: Option<String>,
    accept: Option<String>,
    all: bool,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    let pending_path = writ_dir.join("convergence/pending.json");

    let escalations: Vec<writ_core::convergence::PipelineEscalation> = if pending_path.exists() {
        let data = std::fs::read_to_string(&pending_path)?;
        serde_json::from_str(&data)?
    } else {
        Vec::new()
    };

    if format == "json" {
        if all && accept.is_none() {
            return Err("--all requires --accept (e.g. --accept best)".into());
        }
        if all && accept.is_some() {
            // Resolve all in JSON mode.
            let accept = accept.as_deref().unwrap();
            for esc in &escalations {
                resolve_single(cwd, esc, accept)?;
            }
            let _ = std::fs::remove_file(&pending_path);
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "resolved": escalations.len(),
                    "remaining": 0,
                    "accept": accept,
                }))?
            );
        } else if let Some(ref file) = file {
            let accept = accept.as_deref().unwrap_or("best");
            let esc = escalations
                .iter()
                .find(|e| e.file_path == *file)
                .ok_or_else(|| format!("'{}' is not in the pending escalation list", file))?;
            resolve_single(cwd, esc, accept)?;
            let remaining: Vec<_> = escalations
                .into_iter()
                .filter(|e| e.file_path != *file)
                .collect();
            if remaining.is_empty() {
                let _ = std::fs::remove_file(&pending_path);
            } else {
                let json = serde_json::to_string_pretty(&remaining)?;
                std::fs::write(&pending_path, json)?;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "resolved": file,
                    "accept": accept,
                    "remaining": remaining.len(),
                }))?
            );
        } else {
            println!("{}", serde_json::to_string_pretty(&escalations)?);
        }
        return Ok(());
    }

    // Human-readable output.
    if escalations.is_empty() {
        println!(
            "No pending escalations. Run {} first.",
            "writ converge-all --apply".cyan()
        );
        return Ok(());
    }

    if all {
        let accept = accept
            .as_deref()
            .ok_or("--all requires --accept (left, right, both, or best)")?;
        for esc in &escalations {
            resolve_single(cwd, esc, accept)?;
            println!("  {} {} (--accept {})", "✓".green(), esc.file_path, accept);
        }
        let _ = std::fs::remove_file(&pending_path);
        println!(
            "\n{} {} file(s)",
            "resolved".green().bold(),
            escalations.len()
        );
    } else if let Some(ref file) = file {
        let accept = accept.as_deref().unwrap_or("best");
        let esc = escalations
            .iter()
            .find(|e| e.file_path == *file)
            .ok_or_else(|| format!("'{}' is not in the pending escalation list", file))?;
        resolve_single(cwd, esc, accept)?;
        let remaining: Vec<_> = escalations
            .into_iter()
            .filter(|e| e.file_path != *file)
            .collect();
        if remaining.is_empty() {
            let _ = std::fs::remove_file(&pending_path);
        } else {
            let json = serde_json::to_string_pretty(&remaining)?;
            std::fs::write(&pending_path, json)?;
        }
        println!("{} {}", "resolved".green().bold(), file);
        if !remaining.is_empty() {
            println!("  {} remaining escalation(s)", remaining.len());
        }
    } else {
        // List pending escalations.
        println!(
            "{} pending escalation(s):",
            escalations.len().to_string().bold()
        );
        println!();
        for esc in &escalations {
            let conf_info = esc
                .suggestion_confidence
                .map(|c| format!(" [confidence: {:.0}%]", c * 100.0))
                .unwrap_or_default();
            println!(
                "  {} {} ({}){}",
                "✗".red(),
                esc.file_path.red(),
                esc.reason,
                conf_info.dimmed()
            );
            println!("    {} {}", "recommended:".dimmed(), esc.recommended_action);
        }
        println!();
        println!("{}:", "Resolve with".bold());
        println!(
            "  {} to accept a specific resolution",
            "writ resolve <file> --accept left|right|both|best".cyan()
        );
        println!(
            "  {} to resolve all at once",
            "writ resolve --all --accept best".cyan()
        );
    }

    Ok(())
}

fn resolve_single(
    cwd: &Path,
    esc: &writ_core::convergence::PipelineEscalation,
    accept: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let content = match accept {
        "left" => esc
            .left_content
            .as_ref()
            .ok_or("no left content available for this conflict")?
            .clone(),
        "right" => esc
            .right_content
            .as_ref()
            .ok_or("no right content available for this conflict")?
            .clone(),
        "both" => {
            let left = esc
                .left_content
                .as_ref()
                .ok_or("no left content available")?;
            let right = esc
                .right_content
                .as_ref()
                .ok_or("no right content available")?;
            format!("{}\n{}", left, right)
        }
        "best" => esc
            .suggested_content
            .as_ref()
            .ok_or(
                "no suggestion available for this conflict; use --accept left or --accept right",
            )?
            .clone(),
        other => {
            return Err(format!(
                "unknown accept value '{}' (expected left, right, both, best)",
                other
            )
            .into())
        }
    };

    let file_path = cwd.join(&esc.file_path);
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&file_path, content)?;
    Ok(())
}

fn cmd_spec_show(cwd: &Path, id: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let spec = repo.resolve_spec(id)?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&spec)?);
            return Ok(());
        }
        "human" => {}
        other => {
            return Err(
                format!("unknown format '{other}' for spec show (expected human or json)").into(),
            )
        }
    }

    println!("spec: {}", spec.id);
    println!("  title:       {}", spec.title);
    println!("  status:      {:?}", spec.status);
    println!(
        "  claimed by:  {}",
        spec.claimed_by.as_deref().unwrap_or("unclaimed")
    );
    if let Some(ref creator) = spec.created_by {
        println!("  created by:  {creator}");
    }
    println!(
        "  created:     {}",
        spec.created_at.format("%Y-%m-%d %H:%M:%S UTC")
    );
    if !spec.description.is_empty() {
        println!("  description: {}", spec.description);
    }
    if !spec.file_scope.is_empty() {
        println!("  file scope:  {}", spec.file_scope.join(", "));
    }
    if !spec.depends_on.is_empty() {
        println!("  depends on:  {}", spec.depends_on.join(", "));
    }
    if !spec.sealed_by.is_empty() {
        println!("  sealed by:   {} seal(s)", spec.sealed_by.len());
        for sid in &spec.sealed_by {
            println!("    {}", &sid[..12.min(sid.len())]);
        }
    }

    Ok(())
}

fn cmd_bridge_import(
    cwd: &Path,
    git_ref: &str,
    agent_id: &str,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let agent = AgentIdentity {
        id: agent_id.to_string(),
        agent_type: AgentType::Agent,
    };

    let result = repo.bridge_import(Some(git_ref), agent)?;

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&result)?),
        _ => {
            println!(
                "imported git {} as seal {}",
                &result.git_commit[..12],
                &result.seal_id[..12]
            );
            println!("  ref:   {}", result.git_ref);
            println!("  files: {}", result.files_imported);
        }
    }

    Ok(())
}

fn cmd_bridge_export(
    cwd: &Path,
    branch: &str,
    pr_body: bool,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let result = repo.bridge_export(Some(branch))?;

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&result)?),
        _ => {
            if result.seals_exported == 0 {
                println!("nothing to export — all seals already synced");
            } else {
                println!(
                    "exported {} seal(s) to branch {}",
                    result.seals_exported, result.branch
                );
                for e in &result.exported {
                    println!(
                        "  {} → {} — {}",
                        &e.seal_id[..12],
                        &e.git_commit[..12],
                        e.summary
                    );
                }
            }
        }
    }

    if pr_body && !result.exported.is_empty() {
        println!("\n--- PR Body ---\n");
        println!("## Agent Work Summary\n");
        println!(
            "Exported {} seal(s) from writ to branch `{}`.\n",
            result.seals_exported, result.branch
        );
        println!("| Seal | Agent | Summary |");
        println!("|------|-------|---------|");
        for e in &result.exported {
            let agent = e.agent_id.as_deref().unwrap_or("unknown");
            println!("| `{}` | {} | {} |", &e.seal_id[..12], agent, e.summary);
        }
        println!("\n*Generated by writ bridge export*");
    }

    Ok(())
}

fn cmd_bridge_status(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let status = repo.bridge_status()?;

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&status)?),
        _ => {
            if !status.initialized {
                println!("bridge not initialized — run `writ bridge import` first");
            } else {
                if let Some(ref imp) = status.last_import {
                    println!(
                        "last import: git {} → seal {}",
                        &imp.git_commit[..12],
                        &imp.seal_id[..12]
                    );
                    println!("  ref: {}", imp.git_ref);
                }
                if let Some(ref exp) = status.last_export {
                    println!(
                        "last export: seal {} → git {} (branch: {})",
                        &exp.seal_id[..12],
                        &exp.git_commit[..12],
                        exp.branch
                    );
                }
                println!("pending: {} seal(s) to export", status.pending_export_count);
            }
        }
    }

    Ok(())
}

fn cmd_push(cwd: &Path, remote: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let result = repo.push(remote)?;

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&result)?),
        _ => {
            if !result.head_updated && result.objects_pushed == 0 && result.seals_pushed == 0 {
                println!("everything up-to-date with '{}'", result.remote);
            } else {
                println!("pushed to '{}'", result.remote);
                if result.objects_pushed > 0 {
                    println!("  objects: {}", result.objects_pushed);
                }
                if result.seals_pushed > 0 {
                    println!("  seals:   {}", result.seals_pushed);
                }
                if result.specs_pushed > 0 {
                    println!("  specs:   {}", result.specs_pushed);
                }
                if result.head_updated {
                    println!("  HEAD updated");
                }
            }
        }
    }

    Ok(())
}

fn cmd_pull(cwd: &Path, remote: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let result = repo.pull(remote)?;

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&result)?),
        _ => {
            if !result.head_updated && result.objects_pulled == 0 && result.seals_pulled == 0 {
                println!("already up-to-date with '{}'", result.remote);
            } else {
                println!("pulled from '{}'", result.remote);
                if result.objects_pulled > 0 {
                    println!("  objects: {}", result.objects_pulled);
                }
                if result.seals_pulled > 0 {
                    println!("  seals:   {}", result.seals_pulled);
                }
                if result.specs_pulled > 0 {
                    println!("  specs:   {}", result.specs_pulled);
                }
                if result.head_updated {
                    println!("  HEAD updated");
                }
                if !result.spec_conflicts.is_empty() {
                    println!("  spec conflicts: {}", result.spec_conflicts.len());
                    for c in &result.spec_conflicts {
                        println!(
                            "    {} — field '{}': local='{}' remote='{}'",
                            c.spec_id, c.field, c.local_value, c.remote_value
                        );
                    }
                }
            }
        }
    }

    Ok(())
}

fn cmd_remote_init(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    Repository::remote_init(path)?;
    println!("initialized bare remote at {}", path.display());
    Ok(())
}

fn cmd_remote_add(cwd: &Path, name: &str, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    repo.remote_add(name, path)?;
    println!("remote '{name}' added → {path}");
    Ok(())
}

fn cmd_remote_remove(cwd: &Path, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    repo.remote_remove(name)?;
    println!("remote '{name}' removed");
    Ok(())
}

fn cmd_remote_list(cwd: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let remotes = repo.remote_list()?;

    if remotes.is_empty() {
        println!("no remotes configured");
    } else {
        for (name, entry) in &remotes {
            println!("  {name}\t{}", entry.path);
        }
    }

    Ok(())
}

fn cmd_remote_status(
    cwd: &Path,
    remote: &str,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let status = repo.remote_status(remote)?;

    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&status)?),
        _ => {
            println!("remote '{}' → {}", status.name, status.path);
            let local = status
                .local_head
                .as_deref()
                .map(|h| &h[..12])
                .unwrap_or("(none)");
            let remote_h = status
                .remote_head
                .as_deref()
                .map(|h| &h[..12])
                .unwrap_or("(none)");
            println!("  local HEAD:  {local}");
            println!("  remote HEAD: {remote_h}");
            println!("  ahead:  {}", status.ahead);
            println!("  behind: {}", status.behind);
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// writ verify
// ---------------------------------------------------------------------------

fn cmd_verify(
    cwd: &std::path::Path,
    _chain: bool,
    all_chains: bool,
    seal_id: Option<&str>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    // Each helper prints its report (JSON or human) and returns whether
    // everything checked out. Any reported failure exits 1.
    let valid = if let Some(id) = seal_id {
        cmd_verify_seal(&repo, id, format)?
    } else if all_chains {
        cmd_verify_all_chains(&repo, format)?
    } else {
        // `--chain` and the default both verify the full HEAD chain.
        cmd_verify_chain(&repo, format)?
    };

    if !valid {
        std::io::Write::flush(&mut std::io::stdout())?;
        process::exit(1);
    }
    Ok(())
}

fn cmd_verify_seal(
    repo: &Repository,
    seal_id: &str,
    format: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let full_id = repo.resolve_seal_id(seal_id)?;
    let seal = repo.load_seal(&full_id)?;
    let short_id = &seal.id[..12.min(seal.id.len())];

    // Pre-security seals: no crypto fields at all
    if !seal.is_secured() {
        match format {
            "json" => {
                let json = serde_json::json!({
                    "seal_id": seal.id,
                    "status": "pre-security",
                    "message": "seal created before cryptographic integrity was enabled"
                });
                println!("{}", serde_json::to_string_pretty(&json).unwrap());
            }
            _ => {
                println!("verify seal {short_id}");
                println!("  status: N/A (pre-security seal)");
            }
        }
        return Ok(true);
    }

    let agent_key = repo.agent_verifying_key(&seal.agent.id);
    let result = repo.verify_seal(&seal, agent_key.as_ref());

    // Determine signature status text
    let sig_status = match (seal.signature.is_some(), result.signature_valid) {
        (true, Some(true)) => ("OK", "verified".to_string()),
        (true, Some(false)) => ("FAIL", "signature verification failed".to_string()),
        (true, None) => (
            "N/A",
            "present (unverified: no key for this agent in this store)".to_string(),
        ),
        (false, _) => ("N/A", "not present".to_string()),
    };

    let all_ok = result.content_hash_valid
        && result.chain_hash_valid
        && result.signature_valid != Some(false);

    match format {
        "json" => {
            let json = serde_json::json!({
                "seal_id": seal.id,
                "valid": all_ok,
                "content_hash_valid": result.content_hash_valid,
                "chain_hash_valid": result.chain_hash_valid,
                "signature_present": result.signature_present,
                "signature_valid": result.signature_valid,
                "error": result.error,
            });
            println!("{}", serde_json::to_string_pretty(&json).unwrap());
        }
        _ => {
            println!("{} {}", "verify seal".bold(), short_id.yellow());
            let ch_display = if result.content_hash_valid {
                "OK".green()
            } else {
                "FAIL".red()
            };
            let cc_display = if result.chain_hash_valid {
                "OK".green()
            } else {
                "FAIL".red()
            };
            println!(
                "  content_hash: {} — {}",
                ch_display,
                seal.content_hash.as_deref().map_or("", |h| &h[..12])
            );
            println!(
                "  chain_hash:   {} — {}",
                cc_display,
                seal.chain_hash.as_deref().map_or("", |h| &h[..12])
            );
            let sig_display = match sig_status.0 {
                "OK" => "OK".green(),
                "FAIL" => "FAIL".red(),
                _ => "N/A".dimmed(),
            };
            println!("  signature:    {} — {}", sig_display, sig_status.1);
            if all_ok {
                println!("  result: {}", "VALID".green().bold());
            } else {
                println!(
                    "  result: {} — {}",
                    "INVALID".red().bold(),
                    result.error.as_deref().unwrap_or("unknown")
                );
            }
        }
    }

    // A failed signature check is a reported failure too (shown as FAIL).
    Ok(all_ok && result.signature_valid != Some(false))
}

fn cmd_verify_chain(repo: &Repository, format: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let spinner = if format != "json" {
        Some(make_spinner("verifying seal chain..."))
    } else {
        None
    };

    let mut result = repo.verify_chain(None)?;
    let objects = repo.verify_objects()?;
    result.valid &= objects.is_clean();

    if let Some(sp) = spinner {
        sp.finish_and_clear();
    }

    if result.total_seals == 0 && objects.is_clean() {
        match format {
            "json" => println!(r#"{{"valid":true,"seals_checked":0,"message":"empty chain"}}"#),
            _ => println!("no seals to verify"),
        }
        return Ok(true);
    }

    match format {
        "json" => {
            let json = serde_json::json!({
                "valid": result.valid,
                "seals_checked": result.total_seals,
                "seals_verified": result.verified,
                "seals_unsecured": result.unsecured,
                "seals_signed": result.signed,
                "seals_unsigned": result.unsigned,
                "failures": result.failures.iter().map(|f| {
                    serde_json::json!({
                        "seal": &f.seal_id[..12.min(f.seal_id.len())],
                        "error": f.error,
                    })
                }).collect::<Vec<_>>(),
                "missing_objects": missing_objects_json(&objects.missing_objects),
                "unreadable_trees": &objects.unreadable_trees,
            });
            println!("{}", serde_json::to_string_pretty(&json).unwrap());
        }
        _ => {
            println!(
                "{}: {} seals checked, {} verified, {} pre-security",
                "chain verification".bold(),
                result.total_seals,
                result.verified.to_string().green(),
                result.unsecured.to_string().dimmed()
            );
            println!("  {}", signed_line(&result));
            if !result.valid {
                for f in &result.failures {
                    let short_id = &f.seal_id[..12.min(f.seal_id.len())];
                    println!(
                        "  {} {}: {}",
                        "FAIL".red().bold(),
                        short_id.yellow(),
                        f.error.as_deref().unwrap_or("unknown")
                    );
                }
                print_object_failures(&objects);
                println!(
                    "  result: {} ({} error(s))",
                    "INVALID".red().bold(),
                    result.failures.len()
                        + objects.missing_objects.len()
                        + objects.unreadable_trees.len()
                );
            } else {
                println!("  result: {}", "VALID".green().bold());
            }
        }
    }

    Ok(result.valid)
}

/// Finding 199: signed and unsigned seals by count. Unsigned seals (made
/// before 0.4.5) are reported, never an error; a bad signature is a FAIL.
fn signed_line(result: &writ_core::repo::ChainVerification) -> String {
    format!(
        "{} signed (signature checked against the agent's key), {} unsigned",
        result.signed, result.unsigned
    )
}

/// `missing_objects` as JSON: `[{"hash": .., "path": ..}]`.
fn missing_objects_json(missing: &[writ_core::gc::MissingObject]) -> serde_json::Value {
    missing
        .iter()
        .map(|m| serde_json::json!({ "hash": m.hash, "path": m.referenced_as }))
        .collect()
}

/// One FAIL line per missing object (hash and one path) or unreadable tree.
fn print_object_failures(objects: &writ_core::gc::StoreCheck) {
    for m in &objects.missing_objects {
        println!(
            "  {} missing object {}  {}",
            "FAIL".red().bold(),
            m.hash,
            m.referenced_as
        );
    }
    for t in &objects.unreadable_trees {
        println!(
            "  {} unreadable tree {}  {}: {}",
            "FAIL".red().bold(),
            t.hash,
            t.referenced_as,
            t.reason
        );
    }
}

fn cmd_verify_all_chains(
    repo: &Repository,
    format: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let result = repo.verify_all_chains(None)?;

    match format {
        "json" => {
            let json = serde_json::json!({
                "all_valid": result.all_valid,
                "head_chain": {
                    "valid": result.head_chain.valid,
                    "seals_checked": result.head_chain.total_seals,
                    "seals_verified": result.head_chain.verified,
                    "seals_unsecured": result.head_chain.unsecured,
                    "seals_signed": result.head_chain.signed,
                    "seals_unsigned": result.head_chain.unsigned,
                    "failures": result.head_chain.failures.iter().map(|f| {
                        serde_json::json!({
                            "seal": &f.seal_id[..12.min(f.seal_id.len())],
                            "error": f.error,
                        })
                    }).collect::<Vec<_>>(),
                },
                "spec_chains": result.spec_chains.iter().map(|sc| {
                    serde_json::json!({
                        "spec_id": sc.spec_id,
                        "valid": sc.chain.valid,
                        "seals_checked": sc.chain.total_seals,
                        "seals_verified": sc.chain.verified,
                        "seals_unsecured": sc.chain.unsecured,
                        "seals_signed": sc.chain.signed,
                        "seals_unsigned": sc.chain.unsigned,
                        "failures": sc.chain.failures.iter().map(|f| {
                            serde_json::json!({
                                "seal": &f.seal_id[..12.min(f.seal_id.len())],
                                "error": f.error,
                            })
                        }).collect::<Vec<_>>(),
                    })
                }).collect::<Vec<_>>(),
                "missing_objects": missing_objects_json(&result.missing_objects),
                "unreadable_trees": &result.unreadable_trees,
            });
            println!("{}", serde_json::to_string_pretty(&json).unwrap());
        }
        _ => {
            println!("=== HEAD chain ===");
            println!(
                "  {} seals checked, {} verified, {} pre-security",
                result.head_chain.total_seals,
                result.head_chain.verified,
                result.head_chain.unsecured
            );
            println!("  {}", signed_line(&result.head_chain));
            for f in &result.head_chain.failures {
                let short_id = &f.seal_id[..12.min(f.seal_id.len())];
                println!(
                    "  FAIL {short_id}: {}",
                    f.error.as_deref().unwrap_or("unknown")
                );
            }
            println!(
                "  result: {}",
                if result.head_chain.valid {
                    "VALID"
                } else {
                    "INVALID"
                }
            );

            if result.spec_chains.is_empty() {
                println!("\nno spec branches to verify");
            } else {
                for sc in &result.spec_chains {
                    println!("\n=== spec: {} ===", sc.spec_id);
                    println!(
                        "  {} seals checked, {} verified, {} pre-security",
                        sc.chain.total_seals, sc.chain.verified, sc.chain.unsecured
                    );
                    println!("  {}", signed_line(&sc.chain));
                    for f in &sc.chain.failures {
                        let short_id = &f.seal_id[..12.min(f.seal_id.len())];
                        println!(
                            "  FAIL {short_id}: {}",
                            f.error.as_deref().unwrap_or("unknown")
                        );
                    }
                    println!(
                        "  result: {}",
                        if sc.chain.valid { "VALID" } else { "INVALID" }
                    );
                }
            }

            println!("\n=== objects ===");
            let objects = writ_core::gc::StoreCheck {
                missing_objects: result.missing_objects.clone(),
                unreadable_trees: result.unreadable_trees.clone(),
            };
            if objects.is_clean() {
                println!("  every referenced object present");
                println!("  result: VALID");
            } else {
                print_object_failures(&objects);
                println!("  result: INVALID");
            }

            println!(
                "\noverall: {}",
                if result.all_valid {
                    "ALL CHAINS VALID"
                } else {
                    "SOME CHAINS INVALID"
                }
            );
        }
    }

    Ok(result.all_valid)
}

// ---------------------------------------------------------------------------
// Agent commands (Sprint B)
// ---------------------------------------------------------------------------

fn cmd_agent_register(
    cwd: &Path,
    name: &str,
    trust_level: &str,
    scope: Option<Vec<String>>,
    registered_by: &str,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let trust = TrustLevel::from_str_loose(trust_level).ok_or_else(|| {
        format!(
            "invalid trust level '{trust_level}' — use full, standard, restricted, or untrusted"
        )
    })?;

    let scope_constraints = scope.unwrap_or_default();
    let agent = repo.register_agent(name, registered_by, trust, scope_constraints)?;

    match format {
        "json" => {
            let json = serde_json::to_string_pretty(&agent)?;
            println!("{json}");
        }
        _ => {
            println!("registered agent '{}'", agent.agent_id);
            println!("  trust_level: {:?}", agent.trust_level);
            println!("  public_key:  {}...", &agent.public_key[..16]);
            if agent.scope_constraints.is_empty() {
                println!("  scope:       unrestricted");
            } else {
                println!("  scope:       {}", agent.scope_constraints.join(", "));
            }
        }
    }

    Ok(())
}

/// Finding 199: what a key writ made on an identity's first seal proves.
const FIRST_SEAL_KEY_NOTE: &str = "a key writ made on an identity's first seal proves continuity \
of one identity (every seal signed with it came from whoever held this store's key for that \
name), not who the person or agent is";

/// Identities with a key in this store but no registration: keys writ
/// made on their first seal (finding 199).
fn first_seal_keys(
    repo: &Repository,
    registered: &[writ_core::agent::RegisteredAgent],
) -> Vec<String> {
    writ_core::keystore::KeyStore::open(repo.writ_dir())
        .list_agents()
        .unwrap_or_default()
        .into_iter()
        .filter(|id| id != "convergence" && !registered.iter().any(|a| &a.agent_id == id))
        .collect()
}

fn print_first_seal_keys(keys: &[String]) {
    if keys.is_empty() {
        return;
    }
    println!(
        "\n{} identit{} sign with a key writ made on its first seal: {}",
        keys.len(),
        if keys.len() == 1 { "y" } else { "ies" },
        keys.join(", ")
    );
    println!("  {FIRST_SEAL_KEY_NOTE}");
}

fn cmd_agent_list(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let agents = repo.list_agents()?;
    let first_seal = first_seal_keys(&repo, &agents);

    if agents.is_empty() {
        match format {
            "json" => println!("[]"),
            _ => {
                println!("no registered agents");
                print_first_seal_keys(&first_seal);
            }
        }
        return Ok(());
    }

    match format {
        "json" => {
            let json = serde_json::to_string_pretty(&agents)?;
            println!("{json}");
        }
        _ => {
            println!("{:<20} {:<12} {:<10} SCOPE", "AGENT", "TRUST", "STATUS");
            for agent in &agents {
                let scope = if agent.scope_constraints.is_empty() {
                    "unrestricted".to_string()
                } else {
                    agent.scope_constraints.join(", ")
                };
                println!(
                    "{:<20} {:<12} {:<10} {}",
                    agent.agent_id,
                    format!("{:?}", agent.trust_level).to_lowercase(),
                    format!("{:?}", agent.status).to_lowercase(),
                    scope
                );
            }
            print_first_seal_keys(&first_seal);
        }
    }

    Ok(())
}

fn cmd_agent_show(cwd: &Path, name: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let agent = match repo.load_agent(name) {
        Ok(a) => a,
        Err(e) => {
            // Finding 199: an identity with only a first-seal key.
            let ks = writ_core::keystore::KeyStore::open(repo.writ_dir());
            let Ok(key) = ks.load_agent_verifying_key(name) else {
                return Err(e.into());
            };
            let public_key = writ_core::crypto::verifying_key_to_hex(&key);
            match format {
                "json" => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "agent_id": name,
                        "registered": false,
                        "public_key": public_key,
                        "key_origin": "first_seal",
                        "proves": FIRST_SEAL_KEY_NOTE,
                    }))?
                ),
                _ => {
                    println!("agent: {name} (not registered)");
                    println!("  public_key:    {public_key}");
                    println!("  key:           made by writ on this identity's first seal");
                    println!("  {FIRST_SEAL_KEY_NOTE}");
                }
            }
            return Ok(());
        }
    };

    match format {
        "json" => {
            let json = serde_json::to_string_pretty(&agent)?;
            println!("{json}");
        }
        _ => {
            println!("agent: {}", agent.agent_id);
            println!("  status:        {:?}", agent.status);
            println!("  trust_level:   {:?}", agent.trust_level);
            println!("  public_key:    {}", agent.public_key);
            println!("  registered_at: {}", agent.registered_at.to_rfc3339());
            println!("  registered_by: {}", agent.registered_by);
            if agent.scope_constraints.is_empty() {
                println!("  scope:         unrestricted");
            } else {
                for s in &agent.scope_constraints {
                    println!("  scope:         {s}");
                }
            }
            if let Some(ref reason) = agent.revocation_reason {
                println!(
                    "  revoked_at:    {}",
                    agent.revoked_at.unwrap().to_rfc3339()
                );
                println!("  reason:        {reason}");
            }
        }
    }

    Ok(())
}

fn cmd_agent_revoke(
    cwd: &Path,
    name: &str,
    reason: &str,
    compromise_timestamp: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    let ts = match compromise_timestamp {
        Some(s) => {
            let parsed = chrono::DateTime::parse_from_rfc3339(s)
                .map_err(|e| format!("invalid timestamp '{}': {}", s, e))?;
            Some(parsed.with_timezone(&chrono::Utc))
        }
        None => None,
    };

    let agent = repo.revoke_agent_with_compromise(name, reason, ts)?;

    println!("agent '{name}' revoked: {reason}");

    // Report flagged seals
    let flagged = repo.flagged_seal_ids()?;
    if !flagged.is_empty() {
        println!(
            "  {} seal(s) flagged as potentially compromised",
            flagged.len()
        );
        if let Some(t) = ts {
            println!("  compromise window: {} to now", t.to_rfc3339());
        } else if let Some(t) = agent.revoked_at {
            println!("  compromise window: {} (revocation time)", t.to_rfc3339());
        }
    }

    Ok(())
}

fn cmd_agent_suspend(cwd: &Path, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    repo.suspend_agent(name)?;
    println!("agent '{name}' suspended");
    Ok(())
}

fn cmd_agent_reactivate(cwd: &Path, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    repo.reactivate_agent(name)?;
    println!("agent '{name}' reactivated");
    Ok(())
}

fn cmd_agent_scope(
    cwd: &Path,
    name: &str,
    add: Option<String>,
    remove: Option<String>,
    list: bool,
    set: Option<Vec<String>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    if let Some(patterns) = set {
        let updated = repo.update_agent(
            name,
            AgentUpdate {
                scope_constraints: Some(patterns),
                ..Default::default()
            },
        )?;
        println!("scope for '{}' set to:", name);
        if updated.scope_constraints.is_empty() {
            println!("  unrestricted");
        } else {
            for s in &updated.scope_constraints {
                println!("  {s}");
            }
        }
        return Ok(());
    }

    if let Some(pattern) = add {
        let agent = repo.load_agent(name)?;
        let mut constraints = agent.scope_constraints.clone();
        if !constraints.contains(&pattern) {
            constraints.push(pattern.clone());
        }
        repo.update_agent(
            name,
            AgentUpdate {
                scope_constraints: Some(constraints),
                ..Default::default()
            },
        )?;
        println!("added '{pattern}' to scope for '{name}'");
        return Ok(());
    }

    if let Some(pattern) = remove {
        let agent = repo.load_agent(name)?;
        let constraints: Vec<String> = agent
            .scope_constraints
            .into_iter()
            .filter(|s| s != &pattern)
            .collect();
        repo.update_agent(
            name,
            AgentUpdate {
                scope_constraints: Some(constraints),
                ..Default::default()
            },
        )?;
        println!("removed '{pattern}' from scope for '{name}'");
        return Ok(());
    }

    // Default: list scope (also triggered by --list flag)
    let _ = list; // flag is consumed but default behavior is the same
    let agent = repo.load_agent(name)?;
    if agent.scope_constraints.is_empty() {
        println!("scope for '{}': unrestricted", name);
    } else {
        println!("scope for '{}':", name);
        for s in &agent.scope_constraints {
            println!("  {s}");
        }
    }

    Ok(())
}

// -------------------------------------------------------------------
// Security commands
// -------------------------------------------------------------------

fn cmd_security_events(
    cwd: &Path,
    severity: Option<&str>,
    event_type: Option<&str>,
    limit: Option<usize>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    let severity_filter = match severity {
        Some("info") => Some(writ_core::security::Severity::Info),
        Some("warning") => Some(writ_core::security::Severity::Warning),
        Some("critical") => Some(writ_core::security::Severity::Critical),
        Some(other) => {
            eprintln!(
                "unknown severity '{}' — expected info, warning, or critical",
                other
            );
            std::process::exit(1);
        }
        None => None,
    };

    let logger = writ_core::security::SecurityEventLogger::new(&writ_dir);
    let mut events = logger.read_events(severity_filter.as_ref())?;

    // Apply event_type filter if specified.
    if let Some(et) = event_type {
        events.retain(|e| e.event_type == et);
    }

    let events: Vec<_> = if let Some(n) = limit {
        events.into_iter().rev().take(n).collect()
    } else {
        events.into_iter().rev().collect()
    };

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&events)?);
        }
        _ => {
            if events.is_empty() {
                println!("no security events recorded");
                if let Some(sev) = severity {
                    println!("  {}", format!("(filtered by severity: {})", sev).dimmed());
                }
                return Ok(());
            }

            println!(
                "{} security event(s){}:",
                events.len().to_string().bold(),
                severity
                    .map(|s| format!(" (severity: {})", s))
                    .unwrap_or_default()
            );
            println!();

            for event in &events {
                let sev_label = match event.severity {
                    writ_core::security::Severity::Info => "INFO".dimmed(),
                    writ_core::security::Severity::Warning => "WARN".yellow().bold(),
                    writ_core::security::Severity::Critical => "CRIT".red().bold(),
                };
                let agent = event
                    .agent_id
                    .as_deref()
                    .map(|a| format!(" agent={}", a.cyan()))
                    .unwrap_or_default();
                let ts = event
                    .timestamp
                    .format("%Y-%m-%d %H:%M:%S UTC")
                    .to_string()
                    .dimmed();

                println!(
                    "[{}] {} {}{}",
                    sev_label,
                    ts,
                    event.event_type.cyan(),
                    agent
                );
                println!("  {}", event.details);
                println!();
            }
        }
    }

    Ok(())
}

// -------------------------------------------------------------------
// Analytics
// -------------------------------------------------------------------

fn cmd_analytics(
    cwd: &Path,
    agent_filter: Option<&str>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use writ_core::analytics::AnalyticsReport;

    let writ_dir = writ_core::locate::store_for(&cwd);
    let report = AnalyticsReport::generate(&writ_dir)?;

    let agents: Vec<_> = match agent_filter {
        Some(id) => report
            .agents
            .iter()
            .filter(|a| a.agent_id == id)
            .cloned()
            .collect(),
        None => report.agents.clone(),
    };

    if format == "json" {
        let output = if agent_filter.is_some() {
            serde_json::json!({
                "generated_at": report.generated_at,
                "agents": agents,
            })
        } else {
            serde_json::to_value(&report)?
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    if report.total_seals == 0 {
        println!(
            "{} No seals yet. Run some agents and come back.",
            "·".dimmed()
        );
        return Ok(());
    }

    if agents.is_empty() {
        println!(
            "{} No data for agent '{}'.",
            "·".dimmed(),
            agent_filter.unwrap_or("")
        );
        return Ok(());
    }

    println!("{}", "Agent Performance Analytics".bold());
    println!();
    if let Some(range) = &report.time_range {
        let hours = range.duration_secs as f64 / 3600.0;
        println!(
            "  {} {} seal(s) across {} agent(s), {} spec(s) over {:.1}h",
            "·".cyan(),
            report.total_seals,
            report.total_agents,
            report.total_specs,
            hours
        );
        println!();
    }

    for metrics in &agents {
        println!("  {}", metrics.agent_id.bold());
        println!(
            "    seals:           {} (across {} spec{})",
            metrics.seal_count,
            metrics.spec_count,
            if metrics.spec_count == 1 { "" } else { "s" }
        );
        println!(
            "    files changed:   {} ({} added, {} modified, {} deleted)",
            metrics.files_changed,
            metrics.files_added,
            metrics.files_modified,
            metrics.files_deleted
        );
        println!(
            "    avg per seal:    {:.1} files",
            metrics.avg_files_per_seal
        );
        println!(
            "    avg per spec:    {:.1} seals",
            metrics.avg_seals_per_spec
        );
        if let Some(interval) = metrics.avg_seal_interval_secs {
            let mins = interval as f64 / 60.0;
            println!("    seal cadence:    every {:.1} min", mins);
        }
        let active_mins = metrics.active_duration_secs as f64 / 60.0;
        if active_mins >= 1.0 {
            println!("    active time:     {:.1} min", active_mins);
        }
        if metrics.warning_count > 0 {
            println!(
                "    warnings:        {} {}",
                metrics.warning_count,
                "(scope, ghost, etc.)".dimmed()
            );
        }
        if metrics.convergence_triggered > 0 {
            let rate = if metrics.convergence_triggered > 0 {
                metrics.convergence_succeeded as f64 / metrics.convergence_triggered as f64 * 100.0
            } else {
                0.0
            };
            println!(
                "    convergence:     {}/{} succeeded ({:.0}%)",
                metrics.convergence_succeeded, metrics.convergence_triggered, rate
            );
        }
        println!();
    }

    Ok(())
}

// -------------------------------------------------------------------
// GC commands
// -------------------------------------------------------------------

fn cmd_gc_audit(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    use writ_core::gc::{
        find_committed_prunable, find_orphaned_objects, load_all_seals, StorageReport,
    };
    use writ_core::spec::CommitState;

    let repo = Repository::open_from_dir(cwd)?;
    let specs = repo.list_specs()?;
    let writ_dir = writ_core::locate::store_for(&cwd);
    let all_seals = load_all_seals(&writ_dir)?;

    // Storage overview.
    let report = StorageReport::scan(&writ_dir, 0)?;

    // Categorize specs.
    let active_specs: Vec<_> = specs
        .iter()
        .filter(|s| matches!(s.commit_state, CommitState::Uncommitted))
        .collect();
    let committed_specs: Vec<_> = specs
        .iter()
        .filter(|s| matches!(s.commit_state, CommitState::Committed | CommitState::Pushed))
        .collect();

    // Categorize seals.
    let committed_spec_ids: std::collections::HashSet<String> =
        committed_specs.iter().map(|s| s.id.clone()).collect();
    let active_seal_count = all_seals
        .iter()
        .filter(|s| {
            s.spec_id
                .as_ref()
                .map(|id| !committed_spec_ids.contains(id))
                .unwrap_or(true)
        })
        .count();
    let committed_seal_count = all_seals.len() - active_seal_count;

    // Find prunable data.
    let orphans = find_orphaned_objects(&writ_dir, &all_seals)?;
    let orphan_bytes: u64 = orphans.iter().map(|o| o.size_bytes).sum();
    let committed_prunable = find_committed_prunable(&writ_dir, &specs, &all_seals, 0)?;

    if format == "json" {
        let output = serde_json::json!({
            "total_other_bytes": report.other_bytes,
            "total_seal_bytes": report.seal_bytes,
            "total_seals": all_seals.len(),
            "active_seals": active_seal_count,
            "committed_seals": committed_seal_count,
            "active_specs": active_specs.len(),
            "committed_specs": committed_specs.len(),
            "orphaned_objects": orphans.len(),
            "orphaned_bytes": orphan_bytes,
            "committed_prunable_objects": committed_prunable.object_hashes.len(),
            "committed_prunable_bytes": committed_prunable.total_bytes,
            "committed_prunable_seals": committed_prunable.seal_ids.len(),
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("{}", "Storage Audit".bold());
        println!();
        println!("  {}", "Overview".underline());
        println!(
            "    Objects:  {:.1} MB",
            report.other_bytes as f64 / 1_048_576.0
        );
        println!(
            "    Seals:    {:.1} MB ({} total)",
            report.seal_bytes as f64 / 1_048_576.0,
            all_seals.len()
        );
        println!(
            "    Specs:    {} active, {} committed",
            active_specs.len(),
            committed_specs.len()
        );
        println!(
            "    Seals:    {} active, {} committed",
            active_seal_count, committed_seal_count
        );

        println!();
        println!("  {}", "Reclaimable".underline());
        println!(
            "    Orphaned objects:     {} ({:.1} MB)",
            orphans.len(),
            orphan_bytes as f64 / 1_048_576.0
        );
        println!(
            "    Committed objects:    {} ({:.1} MB)",
            committed_prunable.object_hashes.len(),
            committed_prunable.total_bytes as f64 / 1_048_576.0
        );
        println!(
            "    Committed seals:      {}",
            committed_prunable.seal_ids.len()
        );

        let total_reclaimable = orphan_bytes + committed_prunable.total_bytes;
        println!();
        println!(
            "    {} {:.1} MB reclaimable via `writ gc run` and `writ gc run --committed`",
            "Total:".bold(),
            total_reclaimable as f64 / 1_048_576.0
        );

        if committed_prunable.object_hashes.is_empty() && orphans.is_empty() {
            println!();
            println!("  {} Storage is clean. Nothing to prune.", "✓".green());
        }
    }

    Ok(())
}

/// Print each missing object (hash and one referencing path) and each
/// unreadable tree, one per line, to stderr.
fn print_store_problems(check: &writ_core::gc::StoreCheck) {
    for m in &check.missing_objects {
        eprintln!(
            "  {} {}  {}",
            "MISSING".red().bold(),
            m.hash,
            m.referenced_as
        );
    }
    for t in &check.unreadable_trees {
        eprintln!(
            "  {} {}  {}: {}",
            "UNREADABLE".red().bold(),
            t.hash,
            t.referenced_as,
            t.reason
        );
    }
}

/// Before gc run deletes anything, check that every live object is present.
/// Aborts with the list unless `--force`; a dry run only warns.
fn gc_store_precheck(
    writ_dir: &std::path::Path,
    dry_run: bool,
    force: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }
    let check = writ_core::gc::check_store(writ_dir)?;
    if check.is_clean() {
        return Ok(());
    }
    let count = check.missing_objects.len() + check.unreadable_trees.len();
    eprintln!(
        "{} {} referenced object(s) missing or unreadable:",
        "store check failed:".red().bold(),
        count
    );
    print_store_problems(&check);
    if dry_run || force {
        eprintln!(
            "  {}",
            if dry_run {
                "dry run: continuing, nothing will be deleted"
            } else {
                "--force: proceeding anyway"
            }
            .yellow()
        );
        return Ok(());
    }
    Err(format!(
        "gc run aborted: {count} referenced object(s) missing; run `writ verify --all-chains` for details, or pass --force to proceed"
    )
    .into())
}

fn cmd_gc_committed(
    cwd: &Path,
    dry_run: bool,
    yes: bool,
    keep_days: u64,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use writ_core::gc::{execute_plan, GcPlan};

    let repo = Repository::open_from_dir(cwd)?;
    let specs = repo.list_specs()?;
    let writ_dir = writ_core::locate::store_for(&cwd);

    let plan = GcPlan::generate_committed(&writ_dir, &specs, keep_days)?;
    let json = match format {
        "json" => true,
        "human" => false,
        other => return Err(format!("unknown format '{other}' (expected human or json)").into()),
    };
    // Finding 37: --format json prints the plan; with --yes it runs the
    // plan and prints the result. JSON mode never prompts.
    if json {
        if dry_run || plan.actions.is_empty() || !yes {
            println!("{}", serde_json::to_string_pretty(&plan)?);
            return Ok(());
        }
        let result = execute_plan(&writ_dir, &plan, &specs)?;
        let out = serde_json::json!({
            "objects_pruned": result.objects_pruned,
            "bytes_freed": result.bytes_freed,
            "seals_archived": result.seals_archived,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if plan.actions.is_empty() {
        println!(
            "{} Nothing to prune. No committed specs past the {}-day keep period.",
            "✓".green(),
            keep_days
        );
        return Ok(());
    }

    // Display the plan.
    println!("{}", "Committed spec pruning plan:".bold());
    for action in &plan.actions {
        if let writ_core::gc::GcAction::PruneCommitted {
            spec_ids,
            object_count,
            seal_count,
            total_bytes,
            reason: _,
        } = action
        {
            println!(
                "  {} {} object(s) + {} seal(s) from {} spec(s) — {:.1} MB",
                "·".cyan(),
                object_count,
                seal_count,
                spec_ids.len(),
                *total_bytes as f64 / 1_048_576.0
            );
            for id in spec_ids {
                println!("    {} {}", "spec".dimmed(), id.dimmed());
            }
        }
    }
    println!();
    println!("  {}", plan.summary.summary_line);

    if dry_run {
        println!();
        println!("{}", "DRY RUN — no changes made.".yellow().bold());
        return Ok(());
    }

    // Confirm unless --yes.
    if !yes {
        print!("\nProceed? [y/N] ");
        std::io::Write::flush(&mut std::io::stdout())?;
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            println!("Aborted.");
            return Ok(());
        }
    }

    let result = execute_plan(&writ_dir, &plan, &specs)?;

    println!();
    println!(
        "{} Pruned {} object(s), freed {:.1} MB. {} seal(s) archived to gc-log.jsonl.",
        "✓".green().bold(),
        result.objects_pruned,
        result.bytes_freed as f64 / 1_048_576.0,
        result.seals_archived,
    );

    Ok(())
}

fn cmd_gc_run(
    cwd: &Path,
    dry_run: bool,
    yes: bool,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    let config = writ_core::gc::GcConfig::load(&writ_dir)?;
    let repo = Repository::open_from_dir(cwd)?;
    let specs = repo.list_specs()?;
    let logger = writ_core::security::SecurityEventLogger::new(&writ_dir);
    let events = logger.read_events(None)?;

    let plan = writ_core::gc::GcPlan::generate(&writ_dir, &config, &specs, &events)?;

    if dry_run {
        match format {
            "json" => {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            }
            _ => {
                println!(
                    "{} {}",
                    "GC dry run".bold(),
                    format!("— {}", plan.summary.summary_line).dimmed()
                );
                println!();
                let usage_pct = plan.storage.usage_pct();
                let usage_colored = if usage_pct >= 90.0 {
                    format!("{:.1}%", usage_pct).red()
                } else if usage_pct >= 70.0 {
                    format!("{:.1}%", usage_pct).yellow()
                } else {
                    format!("{:.1}%", usage_pct).green()
                };
                println!(
                    "  {} {:.1} MB / {:.1} MB ({})",
                    "storage:".dimmed(),
                    plan.storage.total_bytes as f64 / 1_048_576.0,
                    plan.storage.budget_bytes as f64 / 1_048_576.0,
                    usage_colored
                );
                println!();

                if plan.actions.is_empty() {
                    println!("  {}", "nothing to clean".green());
                } else {
                    println!(
                        "  {} action(s) planned ({} transition(s), {} deletion(s), {} event(s) to clean):",
                        plan.summary.total_actions.to_string().bold(),
                        plan.summary.transitions,
                        plan.summary.deletions,
                        plan.summary.events_to_clean
                    );
                    println!();
                    for action in &plan.actions {
                        match action {
                            writ_core::gc::GcAction::TransitionSpec {
                                spec_id,
                                from,
                                to,
                                reason,
                            } => {
                                println!(
                                    "    {}  {}: {} -> {}",
                                    "transition".cyan(),
                                    spec_id.cyan(),
                                    from,
                                    to
                                );
                                println!("                {}", reason.dimmed());
                            }
                            writ_core::gc::GcAction::CleanSpec {
                                spec_id,
                                lifecycle_state,
                                reason,
                            } => {
                                println!(
                                    "    {}  {} ({})",
                                    "clean-spec".cyan(),
                                    spec_id.cyan(),
                                    lifecycle_state
                                );
                                println!("                {}", reason.dimmed());
                            }
                            writ_core::gc::GcAction::CleanSecurityEvents {
                                count,
                                severity,
                                reason,
                            } => {
                                println!(
                                    "    {}  {count} {severity} event(s)",
                                    "clean-events".cyan()
                                );
                                println!("                  {}", reason.dimmed());
                            }
                            writ_core::gc::GcAction::PruneObjects {
                                count,
                                total_bytes,
                                reason,
                            } => {
                                println!(
                                    "    {}  {count} object(s), {:.1} MB",
                                    "prune-objects".cyan(),
                                    *total_bytes as f64 / 1_048_576.0
                                );
                                println!("                   {}", reason.dimmed());
                            }
                            writ_core::gc::GcAction::RecompressObjects {
                                count,
                                estimated_savings_bytes,
                                reason,
                            } => {
                                println!(
                                    "    {}     {count} object(s), ~{:.1} MB savings",
                                    "recompress".cyan(),
                                    *estimated_savings_bytes as f64 / 1_048_576.0
                                );
                                println!("                   {}", reason.dimmed());
                            }
                            writ_core::gc::GcAction::PruneCommitted {
                                spec_ids,
                                object_count,
                                seal_count,
                                total_bytes,
                                reason,
                            } => {
                                println!(
                                    "    {}  {} object(s) + {} seal(s) from {} spec(s), {:.1} MB",
                                    "committed".cyan(),
                                    object_count,
                                    seal_count,
                                    spec_ids.len(),
                                    *total_bytes as f64 / 1_048_576.0
                                );
                                println!("                   {}", reason.dimmed());
                            }
                        }
                    }
                }
            }
        }
        return Ok(());
    }

    // Execute for real.
    if plan.actions.is_empty() {
        match format {
            "json" => println!("{}", serde_json::to_string_pretty(&plan)?),
            _ => println!("nothing to clean"),
        }
        return Ok(());
    }

    // Confirm unless --yes was passed.
    if !yes {
        eprintln!("{}", plan.summary.summary_line);
        let mut details = format!(
            "{} action(s): {} transition(s), {} deletion(s), {} event(s)",
            plan.summary.total_actions,
            plan.summary.transitions,
            plan.summary.deletions,
            plan.summary.events_to_clean
        );
        if plan.summary.objects_to_prune > 0 {
            details.push_str(&format!(
                ", {} object(s) to prune",
                plan.summary.objects_to_prune
            ));
        }
        if plan.summary.objects_to_recompress > 0 {
            details.push_str(&format!(
                ", {} object(s) to recompress",
                plan.summary.objects_to_recompress
            ));
        }
        eprintln!("{details}");
        eprint!("proceed? [y/N] ");
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            eprintln!("gc cancelled");
            return Ok(());
        }
    }

    let result = writ_core::gc::execute_plan(&writ_dir, &plan, &specs)?;

    // If events were marked for cleaning, actually clean the events file.
    if result.events_cleaned > 0 {
        let gc_config = writ_core::gc::GcConfig::load(&writ_dir)?;
        logger.clean_events(&gc_config.security_events)?;
    }

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&result.audit)?);
        }
        _ => {
            println!("{}:", "GC complete".green().bold());
            println!(
                "  {} {} action(s) in {}ms",
                "executed:".dimmed(),
                result.audit.actions_executed.to_string().bold(),
                result.audit.duration_ms
            );
            if !result.specs_cleaned.is_empty() {
                println!(
                    "  {} {}",
                    "cleaned specs:".green(),
                    result.specs_cleaned.join(", ").cyan()
                );
            }
            if !result.transitions_applied.is_empty() {
                for (id, from, to) in &result.transitions_applied {
                    println!(
                        "  {} {} ({from} -> {to})",
                        "transitioned:".green(),
                        id.cyan()
                    );
                }
            }
            if result.events_cleaned > 0 {
                println!("  {} {}", "cleaned events:".green(), result.events_cleaned);
            }
            if result.objects_pruned > 0 {
                println!(
                    "  {} {} object(s), {:.1} MB freed",
                    "pruned:".green(),
                    result.objects_pruned,
                    result.bytes_freed as f64 / 1_048_576.0
                );
            }
            if result.objects_recompressed > 0 {
                println!(
                    "  {} {} object(s), {:.1} MB saved",
                    "recompressed:".green(),
                    result.objects_recompressed,
                    result.recompression_savings as f64 / 1_048_576.0
                );
            }
            if result.audit.actions_skipped > 0 {
                println!(
                    "  {} {} (safety rules)",
                    "skipped:".yellow(),
                    result.audit.actions_skipped
                );
                for s in &result.audit.skipped_details {
                    println!("    {} {}: {}", "-".yellow(), s.action, s.reason);
                }
            }
        }
    }

    Ok(())
}

fn cmd_gc_status(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    let config = writ_core::gc::GcConfig::load(&writ_dir)?;
    let repo = Repository::open_from_dir(cwd)?;
    let specs = repo.list_specs()?;
    let storage = writ_core::gc::StorageReport::scan(&writ_dir, config.budget_bytes)?;

    // Count specs by lifecycle state.
    let mut active = 0usize;
    let mut stale = 0usize;
    let mut completed = 0usize;
    let mut cancelled = 0usize;
    let mut archived = 0usize;

    for spec in &specs {
        match spec.lifecycle_state {
            writ_core::spec::LifecycleState::Active => active += 1,
            writ_core::spec::LifecycleState::Stale => stale += 1,
            writ_core::spec::LifecycleState::Completed => completed += 1,
            writ_core::spec::LifecycleState::Cancelled => cancelled += 1,
            writ_core::spec::LifecycleState::Archived => archived += 1,
        }
    }

    match format {
        "json" => {
            let status = serde_json::json!({
                "storage": storage,
                "usage_pct": storage.usage_pct(),
                "specs": {
                    "total": specs.len(),
                    "active": active,
                    "stale": stale,
                    "completed": completed,
                    "cancelled": cancelled,
                    "archived": archived,
                },
                "mode": config.mode,
                "budget_bytes": config.budget_bytes,
            });
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        _ => {
            println!("{}:", "GC status".bold());
            println!();
            let usage_pct = storage.usage_pct();
            let usage_colored = if usage_pct >= 90.0 {
                format!("{:.1}%", usage_pct).red()
            } else if usage_pct >= 70.0 {
                format!("{:.1}%", usage_pct).yellow()
            } else {
                format!("{:.1}%", usage_pct).green()
            };
            println!(
                "  {} {:.1} MB / {:.1} MB ({})",
                "storage:".dimmed(),
                storage.total_bytes as f64 / 1_048_576.0,
                storage.budget_bytes as f64 / 1_048_576.0,
                usage_colored
            );
            println!("  {} {:?}", "mode:".dimmed(), config.mode);
            println!();
            println!("  specs ({} total):", specs.len());
            println!("    {}    {}", "active:".green(), active);
            if stale > 0 {
                println!("    {}     {}", "stale:".yellow(), stale);
            }
            if completed > 0 {
                println!("    {} {}", "completed:".dimmed(), completed);
            }
            if cancelled > 0 {
                println!("    {} {}", "cancelled:".dimmed(), cancelled);
            }
            if archived > 0 {
                println!("    {}  {}", "archived:".dimmed(), archived);
            }

            // Show stale warnings.
            let stale_specs = repo.scan_stale_specs(&config)?;
            if !stale_specs.is_empty() {
                println!();
                println!("  {}:", "stale candidates".yellow());
                for (id, secs) in &stale_specs {
                    println!("    {}: inactive for {}h", id.yellow(), secs / 3600);
                }
            }

            if storage.usage_pct() >= config.warning_threshold_pct as f64 {
                println!();
                println!(
                    "  {} storage usage above {}% threshold",
                    "WARNING:".yellow().bold(),
                    config.warning_threshold_pct
                );
                println!("  run {} to free space", "`writ gc run`".cyan());
            }
        }
    }

    Ok(())
}

fn cmd_gc_storage(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let storage = repo.storage_report()?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&storage)?);
        }
        _ => {
            println!("{}:", "Storage breakdown".bold());
            println!();
            println!(
                "  {} {:.1} MB",
                "total:          ".dimmed(),
                storage.total_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "seals:          ".dimmed(),
                storage.seal_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "working state:  ".dimmed(),
                storage.working_state_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "security events:".dimmed(),
                storage.security_event_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "keys:           ".dimmed(),
                storage.key_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "agents:         ".dimmed(),
                storage.agent_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "gc metadata:    ".dimmed(),
                storage.gc_bytes as f64 / 1_048_576.0
            );
            println!(
                "  {} {:.1} MB",
                "other:          ".dimmed(),
                storage.other_bytes as f64 / 1_048_576.0
            );
            // Compression stats (if available)
            if let Some(ref cs) = storage.compression {
                println!();
                println!(
                    "  {} {} compressed, {} raw, {} legacy",
                    "compression:".dimmed(),
                    cs.compressed_objects,
                    cs.raw_objects,
                    cs.legacy_objects
                );
                println!(
                    "    ratio: {} ({:.1} MB content in {:.1} MB on disk)",
                    format!("{:.1}x", cs.compression_ratio).cyan(),
                    cs.total_content_bytes as f64 / 1_048_576.0,
                    cs.total_disk_bytes as f64 / 1_048_576.0
                );
            }
            println!();
            if storage.budget_bytes == u64::MAX {
                println!("  {} unlimited (enterprise)", "budget:".dimmed());
            } else {
                let usage_pct = storage.usage_pct();
                let usage_colored = if usage_pct >= 90.0 {
                    format!("{:.1}% used", usage_pct).red()
                } else if usage_pct >= 70.0 {
                    format!("{:.1}% used", usage_pct).yellow()
                } else {
                    format!("{:.1}% used", usage_pct).green()
                };
                println!(
                    "  {} {:.1} MB ({})",
                    "budget:".dimmed(),
                    storage.budget_bytes as f64 / 1_048_576.0,
                    usage_colored
                );
            }
        }
    }

    Ok(())
}

fn cmd_gc_log(cwd: &Path, limit: usize, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    let logger = writ_core::security::GcAuditLogger::new(&writ_dir);
    let records = logger.read_last(limit)?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&records)?);
        }
        _ => {
            if records.is_empty() {
                println!("no GC audit records");
                return Ok(());
            }

            println!("{} GC audit record(s):", records.len().to_string().bold());
            println!();
            for record in &records {
                let ts = record
                    .executed_at
                    .format("%Y-%m-%d %H:%M:%S UTC")
                    .to_string()
                    .dimmed();
                let trigger = format!("{:?}", record.triggered_by).cyan();
                println!(
                    "  {} ({}) — {}/{} executed, {} skipped, {}ms",
                    ts,
                    trigger,
                    record.actions_executed,
                    record.actions_planned,
                    record.actions_skipped,
                    record.duration_ms
                );
                if record.space_freed_bytes > 0 {
                    println!(
                        "    {} {:.1} MB",
                        "freed:".green(),
                        record.space_freed_bytes as f64 / 1_048_576.0
                    );
                }
                if !record.skipped_details.is_empty() {
                    for s in &record.skipped_details {
                        println!("    {} {} — {}", "skipped:".yellow(), s.action, s.reason);
                    }
                }
            }
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Config commands
// ---------------------------------------------------------------------------

fn cmd_config_set(
    cwd: &Path,
    key: &str,
    value: &str,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    if !writ_core::settings::WritSettings::is_valid_key(key) {
        return Err(format!("unknown setting '{key}'").into());
    }

    let mut settings = writ_core::settings::WritSettings::load(&writ_dir)?;
    settings.set(key, value)?;
    settings.save(&writ_dir)?;

    match format {
        "json" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "key": key,
                    "value": value,
                    "status": "saved"
                }))?
            );
        }
        _ => {
            println!("{} {} = {}", "set".green(), key, value);
        }
    }

    Ok(())
}

fn cmd_config_get(cwd: &Path, key: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    if !writ_core::settings::WritSettings::is_valid_key(key) {
        return Err(format!("unknown setting '{key}'").into());
    }

    let settings = writ_core::settings::WritSettings::load(&writ_dir)?;
    let value = settings.get(key);

    // Find the default for display purposes
    let key_meta = writ_core::settings::WritSettings::keys()
        .iter()
        .find(|k| k.key == key);
    let default_str = key_meta.map_or("(unknown)", |k| k.default_value);

    match format {
        "json" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "key": key,
                    "value": value,
                    "default": default_str,
                    "source": if value.is_some() { "settings" } else { "default" }
                }))?
            );
        }
        _ => match value {
            Some(v) => println!("{}: {}", key, v),
            None => println!(
                "{}: {} (default: {})",
                key,
                "(not set)".dimmed(),
                default_str
            ),
        },
    }

    Ok(())
}

fn cmd_config_list(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    let settings = writ_core::settings::WritSettings::load(&writ_dir)?;

    match format {
        "json" => {
            println!("{}", serde_json::to_string_pretty(&settings)?);
        }
        _ => {
            println!(
                "{:<45} {:<15} {}",
                "KEY".bold(),
                "VALUE".bold(),
                "DEFAULT".bold()
            );
            for key_info in writ_core::settings::WritSettings::keys() {
                let value = settings.get(key_info.key);
                let val_display = match &value {
                    Some(v) => v.to_string(),
                    None => "(not set)".dimmed().to_string(),
                };
                println!(
                    "{:<45} {:<15} {}",
                    key_info.key,
                    val_display,
                    key_info.default_value.dimmed()
                );
            }
        }
    }

    Ok(())
}

fn cmd_config_unset(cwd: &Path, key: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let writ_dir = writ_core::locate::store_for(&cwd);
    if !writ_dir.exists() {
        return Err("not a writ repository (no .writ directory)".into());
    }

    if !writ_core::settings::WritSettings::is_valid_key(key) {
        return Err(format!("unknown setting '{key}'").into());
    }

    let mut settings = writ_core::settings::WritSettings::load(&writ_dir)?;
    settings.unset(key)?;
    settings.save(&writ_dir)?;

    match format {
        "json" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "key": key,
                    "status": "unset"
                }))?
            );
        }
        _ => {
            println!("{} {} (reset to default)", "unset".green(), key);
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// MCP Server
// ---------------------------------------------------------------------------

/// Generate .mcp.json for Claude Code MCP discovery.
/// Only writes if file doesn't exist or content differs (idempotent).
/// MS.30 + V3.7: Append commented `[watch]` and `[convergence]` sections
/// to config.toml so users can discover and customize settings.
fn append_watch_config_comment(config_path: &std::path::Path) {
    let watch_comment = r#"

# Watch daemon configuration (uncomment to customize)
# `writ doctor` says when watch is not running and more than one agent holds a live claim.
# [watch]
# interval = 5              # seconds between polls (min: 1)
# auto_converge = true       # auto-converge overlapping seals
# max_retries = 3            # max convergence retries (min: 1)
# log_file = ".writ/watch.log"  # log file, relative to project root
"#;
    let convergence_comment = r#"
# Convergence configuration (uncomment to customize)
# Controls how seal-tree convergence fires when specs complete.
# [convergence]
# trigger = "incremental"       # "incremental" (on each spec completion) or "deferred" (only at finish)
# surface_conflicts = true      # show conflicts immediately in watch output
# strategy = "escalate"         # "escalate" (safe), "three-way-merge", or "most-recent" (lossy)
"#;
    if let Ok(existing) = std::fs::read_to_string(config_path) {
        let mut content = existing;
        if !content.contains("[watch]") {
            content.push_str(watch_comment);
        }
        if !content.contains("[convergence]") {
            content.push_str(convergence_comment);
        }
        let _ = std::fs::write(config_path, content);
    }
}

/// Write writ's server into `.mcp.json`, keeping any other servers. An
/// existing writ entry is never rewritten. With `leave_tracked` (init), a
/// git-tracked file without a writ entry is left alone and reported;
/// `writ mcp-install` passes false and adds the entry.
fn generate_mcp_json(cwd: &Path, leave_tracked: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mcp_path = cwd.join(".mcp.json");
    if !mcp_path.exists() {
        let config = serde_json::json!({ "mcpServers": { "writ": writ_mcp_entry() } });
        std::fs::write(
            &mcp_path,
            format!("{}\n", serde_json::to_string_pretty(&config)?),
        )?;
        return Ok(());
    }
    let existing = std::fs::read_to_string(&mcp_path)?;
    let mut config: serde_json::Value = serde_json::from_str(&existing)
        .map_err(|e| format!("existing .mcp.json is not valid JSON ({e}); left unchanged"))?;
    if config.pointer("/mcpServers/writ").is_some() {
        return Ok(()); // already configured: never rewrite (it may be committed)
    }
    if leave_tracked && git_tracks(cwd, ".mcp.json") {
        return Err(
            "the committed .mcp.json has no writ server; left unchanged. Add it with `writ mcp-install` or by hand".into(),
        );
    }
    // Untracked file with other servers: add writ, keep everything else.
    let servers = config
        .as_object_mut()
        .ok_or("existing .mcp.json is not a JSON object; left unchanged")?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    servers
        .as_object_mut()
        .ok_or("existing .mcp.json has a non-object mcpServers; left unchanged")?
        .insert("writ".to_string(), writ_mcp_entry());
    std::fs::write(
        &mcp_path,
        format!("{}\n", serde_json::to_string_pretty(&config)?),
    )?;
    Ok(())
}

/// The `.mcp.json` server entry for writ.
fn writ_mcp_entry() -> serde_json::Value {
    serde_json::json!({ "command": "writ", "args": ["mcp-serve"] })
}

/// True when git tracks `rel` in the repository at `cwd` (false outside git).
fn git_tracks(cwd: &Path, rel: &str) -> bool {
    use writ_core::git_ops::{Git2Ops, GitOps};
    Git2Ops::open(cwd)
        .and_then(|g| g.is_tracked(rel))
        .unwrap_or(false)
}

/// What uninit did with `.mcp.json`.
#[derive(Debug, PartialEq, Eq)]
enum McpRemoval {
    /// No file, or no writ entry in it.
    Untouched,
    /// Committed to git: kept as is, it belongs to the project.
    KeptTracked,
    /// Only the writ entry removed; other servers kept.
    EntryRemoved,
    /// The file held only writ's server and was deleted.
    Deleted,
}

/// Remove writ from `.mcp.json` on uninit. A git-tracked file is never
/// touched (a clone must not lose a committed file); an untracked one loses
/// only writ's entry, and is deleted when nothing else is left.
fn remove_mcp_json(cwd: &Path) -> McpRemoval {
    let mcp_path = cwd.join(".mcp.json");
    let Ok(content) = std::fs::read_to_string(&mcp_path) else {
        return McpRemoval::Untouched;
    };
    let Ok(mut config) = serde_json::from_str::<serde_json::Value>(&content) else {
        return McpRemoval::Untouched;
    };
    if config.pointer("/mcpServers/writ").is_none() {
        return McpRemoval::Untouched;
    }
    if git_tracks(cwd, ".mcp.json") {
        return McpRemoval::KeptTracked;
    }
    let servers = config
        .pointer_mut("/mcpServers")
        .and_then(|v| v.as_object_mut());
    let Some(servers) = servers else {
        return McpRemoval::Untouched;
    };
    servers.remove("writ");
    let only_writ = servers.is_empty() && config.as_object().is_some_and(|o| o.len() == 1);
    let written = if only_writ {
        std::fs::remove_file(&mcp_path).map(|_| McpRemoval::Deleted)
    } else {
        serde_json::to_string_pretty(&config)
            .map_err(std::io::Error::other)
            .and_then(|json| std::fs::write(&mcp_path, format!("{json}\n")))
            .map(|_| McpRemoval::EntryRemoved)
    };
    written.unwrap_or_else(|e| {
        eprintln!("{} .mcp.json not updated: {e}", "warning:".yellow().bold());
        McpRemoval::Untouched
    })
}

/// `writ hook` (hidden; every sprint 6 Claude Code hook). Never fails:
/// what the agent should read goes to stdout as the hook's JSON, problems
/// to `.writ/hooks.log`; the exit status is always 0.
fn cmd_hook(cwd: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    if !std::io::stdin().is_terminal() {
        use std::io::Read;
        let _ = std::io::stdin()
            .take(4 * 1024 * 1024)
            .read_to_string(&mut input);
    }
    let outcome = writ_core::auto_seal::run(cwd, &input);
    if let Some(out) = outcome.stdout {
        println!("{out}");
    }
    Ok(())
}

/// `writ session-end` (hidden; the SessionEnd hook). Never opens the
/// repository (no migration, no lock) and never fails the host's exit:
/// problems go to stderr, which the hook discards.
fn cmd_session_end(cwd: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let Some(writ_dir) = writ_core::locate::find_store(&cwd) else {
        return Ok(());
    };
    let mut input = String::new();
    if !std::io::stdin().is_terminal() {
        use std::io::Read;
        let _ = std::io::stdin().take(64 * 1024).read_to_string(&mut input);
    }
    if let Err(e) = writ_core::hooks::session_end::record_current(&writ_dir, &input) {
        eprintln!("writ session-end: {e}");
    }
    Ok(())
}

/// `writ handoff` (U.3). Read only.
fn cmd_handoff(
    cwd: &Path,
    since: Option<&str>,
    format: &str,
    survival: bool,
    commit: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    use writ_core::handoff;
    let repo = Repository::open_from_dir(cwd)?;
    // The receipt (0.4.3): one code path with `writ finish`.
    if commit.is_some() || matches!(format, "pr" | "receipt") {
        use writ_core::receipt;
        let receipts = match (commit, since) {
            (Some(rev), _) => vec![receipt::for_commit(&repo, rev)?],
            (None, Some(s)) => {
                let after = handoff::window_after(&repo, Some(handoff::Since::parse(s)))?;
                receipt::for_window(&repo, after)?
            }
            (None, None) => vec![receipt::pending(&repo)?],
        };
        match format {
            "json" => println!("{}", serde_json::to_string_pretty(&receipts)?),
            "receipt" => println!("{}", receipt::render_all(&receipts, false)),
            _ => print!("{}", receipt::render_all(&receipts, true)),
        }
        return Ok(());
    }
    let h = handoff::handoff(&repo, since.map(handoff::Since::parse), survival)?;
    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&h)?),
        "brief" => print!("{}", handoff::to_brief(&h)),
        "markdown" | "md" | "human" => print!("{}", handoff::to_markdown(&h)),
        other => {
            return Err(format!(
                "unknown --format '{other}': use markdown, brief, json, pr or receipt"
            )
            .into())
        }
    }
    Ok(())
}

/// `writ why <file>` (U.3). Read only.
fn cmd_why(cwd: &Path, path: &str, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let w = writ_core::why::why(&repo, path)?;
    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&w)?),
        "markdown" | "md" | "human" => print!("{}", writ_core::why::to_markdown(&w)),
        other => return Err(format!("unknown --format '{other}': use markdown or json").into()),
    }
    Ok(())
}

fn cmd_mcp_serve(cwd: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let writ_binary = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "writ".to_string());

    let project_dir = cwd.to_string_lossy().to_string();

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(writ_mcp::run_mcp_server(writ_binary, project_dir))?;

    Ok(())
}

fn cmd_mcp_install(cwd: &Path, desktop: bool) -> Result<(), Box<dyn std::error::Error>> {
    if desktop {
        let config_path = dirs_mcp_desktop_config();
        write_mcp_desktop_config(&config_path)?;
        println!(
            "{} Updated Claude Desktop config at {}",
            "✓".green(),
            config_path.display()
        );
        return Ok(());
    }

    // Default: add writ to the project-level .mcp.json, keeping other servers.
    let mcp_path = cwd.join(".mcp.json");
    generate_mcp_json(cwd, false)?;

    println!(
        "{} Generated {} (MCP server for Claude Code)",
        "✓".green(),
        mcp_path.display()
    );
    println!("  Commit this file so collaborators get MCP tools automatically.");

    Ok(())
}

/// Path to Claude Desktop's config file.
fn dirs_mcp_desktop_config() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Claude")
            .join("claude_desktop_config.json")
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Linux / other: XDG-style
        let config = std::env::var("XDG_CONFIG_HOME")
            .or_else(|_| std::env::var("HOME").map(|h| format!("{}/.config", h)))
            .unwrap_or_else(|_| ".config".to_string());
        PathBuf::from(config)
            .join("Claude")
            .join("claude_desktop_config.json")
    }
}

/// Merge writ server entry into Claude Desktop config (preserving existing servers).
fn write_mcp_desktop_config(path: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut config: serde_json::Value = if path.exists() {
        let existing = std::fs::read_to_string(path)?;
        serde_json::from_str(&existing)?
    } else {
        serde_json::json!({})
    };

    let servers = config
        .as_object_mut()
        .ok_or("Desktop config is not a JSON object")?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));

    servers
        .as_object_mut()
        .ok_or("mcpServers is not a JSON object")?
        .insert(
            "writ".to_string(),
            serde_json::json!({
                "command": "writ",
                "args": ["mcp-serve"]
            }),
        );

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let content = serde_json::to_string_pretty(&config)?;
    std::fs::write(path, format!("{}\n", content))?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Workspace
// ---------------------------------------------------------------------------

fn cmd_workspace_create(
    cwd: &Path,
    name: &str,
    path: Option<&Path>,
    specs: Option<&str>,
    from: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let info = repo.create_workspace(name, path, from)?;

    println!(
        "{} Created workspace '{}' at {}",
        "✓".green(),
        info.name,
        info.path.display()
    );

    // Assign specs if --specs was provided.
    if let Some(spec_pattern) = specs {
        let all_specs = repo.list_specs()?;
        let mut assigned = 0;

        if spec_pattern.contains('*') {
            // Glob matching.
            let pattern = spec_pattern.replace('*', "");
            for spec in &all_specs {
                if spec_pattern.starts_with('*') && spec.id.ends_with(&pattern)
                    || spec_pattern.ends_with('*') && spec.id.starts_with(&pattern)
                    || spec.id.contains(&pattern)
                {
                    repo.assign_spec_to_workspace(&spec.id, name)?;
                    assigned += 1;
                }
            }
        } else {
            // Comma-separated exact match.
            for id in spec_pattern.split(',') {
                let id = id.trim();
                if !id.is_empty() {
                    match repo.assign_spec_to_workspace(id, name) {
                        Ok(()) => assigned += 1,
                        Err(e) => eprintln!("  {}: {}", "warning".yellow(), e),
                    }
                }
            }
        }

        if assigned > 0 {
            println!(
                "{} Assigned {} spec{} to workspace '{}'",
                "✓".green(),
                assigned,
                if assigned == 1 { "" } else { "s" },
                name
            );
        } else {
            eprintln!(
                "  {}: no specs matched pattern '{}'",
                "warning".yellow(),
                spec_pattern
            );
        }
    }

    Ok(())
}

fn cmd_workspace_status(
    cwd: &Path,
    name: Option<&str>,
    format: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let workspaces = repo.list_workspaces()?;

    let ws_name = name.unwrap_or(repo.active_workspace());

    let ws = workspaces
        .iter()
        .find(|w| w.name == ws_name)
        .ok_or_else(|| {
            Box::<dyn std::error::Error>::from(format!("workspace '{}' not found", ws_name))
        })?;

    if format == "json" {
        println!("{}", serde_json::to_string_pretty(&ws)?);
        return Ok(());
    }

    let path_str = if ws.is_main {
        ".".to_string()
    } else {
        ws.path.display().to_string()
    };

    println!("Workspace: {}", ws.name.cyan().bold());
    println!("  Path:       {}", path_str);
    println!("  Specs:      {}", ws.spec_count);
    println!(
        "  HEAD seal:  {}",
        ws.head_seal.as_deref().unwrap_or("(none)")
    );
    if ws.is_main {
        println!("  Type:       base workspace");
    }

    // Show assigned specs.
    let all_specs = repo.list_specs()?;
    let assigned: Vec<_> = all_specs
        .iter()
        .filter(|s| {
            s.workspace.as_deref() == Some(ws_name) || (ws.is_main && s.workspace.is_none())
        })
        .collect();

    if !assigned.is_empty() {
        println!();
        println!("  Specs:");
        for spec in &assigned {
            let status = format!("{:?}", spec.status).to_lowercase();
            println!("    {} — {} [{}]", spec.id, spec.title, status);
        }
    }

    Ok(())
}

fn cmd_workspace_list(cwd: &Path, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let workspaces = repo.list_workspaces()?;

    if format == "json" {
        println!("{}", serde_json::to_string_pretty(&workspaces)?);
        return Ok(());
    }

    if workspaces.is_empty() {
        println!("No workspaces found.");
        return Ok(());
    }

    for ws in &workspaces {
        let path_str = if ws.is_main {
            ".".to_string()
        } else {
            ws.path.display().to_string()
        };

        let suffix = if ws.is_main {
            "  base workspace".to_string()
        } else {
            String::new()
        };

        println!(
            "  {:<20} {:<25} {} specs{}",
            ws.name, path_str, ws.spec_count, suffix
        );
    }

    Ok(())
}

fn cmd_workspace_delete(
    cwd: &Path,
    name: &str,
    keep_files: bool,
    force: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;

    if !force {
        eprintln!(
            "{}",
            format!("About to delete workspace '{name}'. This removes workspace state.").yellow()
        );
        if !keep_files {
            eprintln!(
                "{}",
                "  The parallel working directory will also be removed.".yellow()
            );
        }
        eprint!("Continue? [y/N] ");
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            eprintln!("Aborted.");
            return Ok(());
        }
    }

    repo.delete_workspace(name, keep_files)?;
    println!("Workspace '{}' deleted.", name);
    Ok(())
}

// ---------------------------------------------------------------------------
// Doctor
// ---------------------------------------------------------------------------

fn cmd_doctor(
    cwd: &Path,
    format: &str,
    fix: bool,
    allow_missing: &[String],
    survival: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if !allow_missing.is_empty() {
        let repo = Repository::open_from_dir(cwd)?;
        let all = writ_core::doctor::add_allow_missing(repo.writ_dir(), allow_missing)?;
        eprintln!(
            "recorded in .writ/config.toml: {}",
            writ_core::doctor::allow_missing_config_line(&all)
        );
    }
    if fix {
        eprintln!(
            "{} --fix is reserved for a future release; each finding prints its fix command.",
            "note:".yellow()
        );
    }
    let report = match Repository::open_from_dir(cwd) {
        Ok(repo) if survival => writ_core::doctor::run_survival(&repo)?,
        Ok(repo) => writ_core::doctor::run(&repo)?,
        Err(e) => match writ_core::doctor::open_refusal_report(&e) {
            Some(report) => report,
            None => return Err(e.into()),
        },
    };

    if format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_doctor_human(&report);
    }

    if !report.clean {
        std::io::Write::flush(&mut std::io::stdout())?;
        process::exit(1);
    }
    Ok(())
}

/// After a successful seal or spec done, print doctor when it is not clean
/// (finding 90): agents read context once, so a state that appears mid-run
/// must reach them through the commands they keep running. Warm fast tier.
fn with_doctor_notice(
    cwd: &Path,
    result: Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    result?;
    if let Ok(repo) = Repository::open_from_dir(cwd) {
        if let Some(d) = writ_core::doctor::notice(&repo) {
            print_doctor_section(&d);
        }
    }
    Ok(())
}

/// The doctor section as human text: headline, then each finding and fix.
fn print_doctor_section(d: &writ_core::context::ContextDoctor) {
    println!();
    println!("{} {}", "doctor:".cyan().bold(), d.headline);
    for f in &d.findings {
        println!("  [{}] {}: {}", f.severity.as_str(), f.check, f.message);
        match &f.fix_command {
            Some(cmd) => println!("    fix: {cmd}"),
            None => println!("    fix: none to paste; needs your decision"),
        }
        println!("    who: {}", f.who_may_fix());
    }
}

/// Human output: headline first (tier and survival state), then one block
/// per finding with its fix command on its own line, ready to paste.
fn print_doctor_human(report: &writ_core::doctor::DoctorReport) {
    println!("{}", report.headline);
    // Finding 260: which survival run this was (cached, incremental, full).
    if let Some(run) = &report.survival_run {
        println!("  {}", run.describe());
    }
    for f in &report.findings {
        let tag = match f.severity {
            writ_core::doctor::Severity::Red => "red".red().to_string(),
            writ_core::doctor::Severity::Yellow => "yellow".yellow().to_string(),
        };
        println!();
        println!("  [{tag}] {}: {}", f.check, f.message);
        if !f.paths.is_empty() {
            let shown: Vec<&str> = f.paths.iter().take(10).map(String::as_str).collect();
            let more = f.paths.len().saturating_sub(shown.len());
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            println!("    paths: {}{suffix}", shown.join(", "));
        }
        match &f.fix_command {
            Some(cmd) => println!("    fix:   {cmd}"),
            None => println!("    fix:   none to paste; this needs your decision (see above)"),
        }
        println!("    who:   {}", f.who_may_fix());
    }
    for note in &report.survival_info {
        println!();
        println!("  [{}] survival: {note}", "info".cyan());
    }
    for note in &report.info {
        println!();
        println!("  [{}] watch: {note}", "info".cyan());
    }
    if let Some(note) = &report.hooks {
        println!();
        println!("  [{}] {note}", "hooks".cyan());
    }
    if !report.next_action.is_empty() {
        println!();
        println!("next: {}", report.next_action);
    }
}

// ---------------------------------------------------------------------------
// Watch command
// ---------------------------------------------------------------------------

fn cmd_watch(
    cwd: &Path,
    interval: Option<u64>,
    no_auto_converge: bool,
    daemon: bool,
    stop: bool,
    status: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // Verify writ is initialized.
    let _repo = Repository::open_from_dir(cwd)?;

    // Resolve watch config: CLI flags > project config > global config > defaults.
    // Uses Haris's config resolution chain (MS.18).
    let project_config = config::ProjectConfig::load(cwd).unwrap_or_default();
    let global_config = config::GlobalConfig::load().unwrap_or_default();
    let resolved = config::resolve_watch_config(&project_config, &global_config)?;

    // CLI flags override resolved config.
    let effective_interval = interval.unwrap_or(resolved.interval);
    let auto_converge = if no_auto_converge {
        false
    } else {
        resolved.auto_converge
    };

    if stop {
        // MS.17: Daemon stop — requires Lee's platform primitives (MS.19).
        return watch_ui::cmd_watch_stop(cwd);
    }

    if status {
        // MS.17: Daemon status — requires Lee's platform primitives (MS.19).
        return watch_ui::cmd_watch_status(cwd);
    }

    // Wire resolved max_retries and log_file through to the watch loop (Amis review fix).
    let effective_max_retries = resolved.max_retries;
    let effective_log_file = resolved.log_file.clone();

    if daemon {
        // MS.17: Daemon start — requires Lee's platform primitives (MS.19).
        return watch_ui::cmd_watch_daemon(
            cwd,
            effective_interval,
            auto_converge,
            effective_max_retries,
            &effective_log_file,
        );
    }

    // Foreground terminal mode (default).
    watch_ui::cmd_watch_foreground(
        cwd,
        effective_interval,
        auto_converge,
        effective_max_retries,
        &effective_log_file,
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding 216: most seals leads, ties in listed order, 0 seal auto
    /// specs never lead, a 0 seal hand spec only when nothing has seals.
    #[test]
    fn f216_subject_lead_rules() {
        use writ_core::spec::{AutoSpec, Spec};
        let mk = |id: &str, auto: bool| {
            let mut s = Spec::new(id.into(), format!("{id} title"), String::new());
            if auto {
                s.auto = Some(AutoSpec {
                    session: "s".into(),
                    parent: None,
                    host_agent_id: None,
                    host_agent_type: None,
                    closed_by_session_end: None,
                });
            }
            s
        };
        let (a, b, c) = (mk("a", true), mk("b", false), mk("c", false));
        let specs = [&a, &b, &c];
        assert_eq!(subject_lead(&specs, &[0, 2, 5]).as_deref(), Some("c title"));
        assert_eq!(subject_lead(&specs, &[0, 2, 2]).as_deref(), Some("b title"));
        assert_eq!(subject_lead(&specs, &[0, 0, 0]).as_deref(), Some("b title"));
        assert_eq!(subject_lead(&specs[..1], &[0]), None);
        assert_eq!(subject_lead(&specs[..1], &[1]).as_deref(), Some("a title"));
    }

    // -- common_directory_prefix tests --

    #[test]
    fn test_common_prefix_same_directory() {
        let paths = vec![
            "src/storage/zstd.rs".to_string(),
            "src/storage/compress.rs".to_string(),
            "src/storage/object_store.rs".to_string(),
        ];
        assert_eq!(common_directory_prefix(&paths), "src/storage/");
    }

    #[test]
    fn test_common_prefix_no_overlap() {
        let paths = vec!["src/a.rs".to_string(), "tests/b.rs".to_string()];
        assert_eq!(common_directory_prefix(&paths), "");
    }

    #[test]
    fn test_common_prefix_single_file() {
        let paths = vec!["crates/writ-py/src/lib.rs".to_string()];
        assert_eq!(common_directory_prefix(&paths), "crates/writ-py/src/");
    }

    #[test]
    fn test_common_prefix_empty_list() {
        let paths: Vec<String> = vec![];
        assert_eq!(common_directory_prefix(&paths), "");
    }

    #[test]
    fn test_common_prefix_root_files() {
        let paths = vec!["Cargo.toml".to_string(), "README.md".to_string()];
        assert_eq!(common_directory_prefix(&paths), "");
    }

    #[test]
    fn test_common_prefix_partial_directory_match() {
        // "src/convergence/" and "src/config/" share "src/" not "src/con"
        let paths = vec![
            "src/convergence/phase3.rs".to_string(),
            "src/config/settings.rs".to_string(),
        ];
        assert_eq!(common_directory_prefix(&paths), "src/");
    }

    #[test]
    fn test_common_prefix_nested_match() {
        let paths = vec![
            "crates/writ-core/src/repo.rs".to_string(),
            "crates/writ-core/src/spec.rs".to_string(),
            "crates/writ-core/src/config.rs".to_string(),
        ];
        assert_eq!(common_directory_prefix(&paths), "crates/writ-core/src/");
    }

    #[test]
    fn test_common_prefix_mixed_depth() {
        let paths = vec![
            "crates/writ-py/src/lib.rs".to_string(),
            "crates/writ-py/tests/test_api.py".to_string(),
        ];
        assert_eq!(common_directory_prefix(&paths), "crates/writ-py/");
    }

    // -- compute_spec_groups tests --

    fn make_test_spec(id: &str, files: Vec<&str>) -> writ_core::spec::Spec {
        writ_core::spec::Spec {
            id: id.to_string(),
            slug: String::new(),
            title: format!("Test spec {}", id),
            description: String::new(),
            status: writ_core::spec::SpecStatus::Complete,
            depends_on: vec![],
            file_scope: files.into_iter().map(|f| f.to_string()).collect(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            sealed_by: vec![],
            acceptance_criteria: vec![],
            design_notes: vec![],
            tech_stack: vec![],
            lifecycle_state: writ_core::spec::LifecycleState::Active,
            last_activity: chrono::Utc::now(),
            completion_summary: None,
            commit_state: writ_core::spec::CommitState::Uncommitted,
            completed_at: None,
            commit_hash: None,
            committed_at: None,
            workspace: None,
            claimed_by: None,
            claimed_pid: None,
            claimed_pid_start: None,
            claimed_host: None,
            claimed_at: None,
            release_forced: false,
            genesis_tree: None,
            post_commit_notes: Vec::new(),
            auto: None,
            continues: None,
            created_by: None,
        }
    }

    #[test]
    fn test_group_specs_by_directory() {
        let s1 = make_test_spec(
            "S-001",
            vec!["src/storage/zstd.rs", "src/storage/compress.rs"],
        );
        let s2 = make_test_spec("S-002", vec!["src/storage/object_store.rs"]);
        let s3 = make_test_spec("S-003", vec!["crates/writ-py/src/lib.rs"]);

        let specs: Vec<&writ_core::spec::Spec> = vec![&s1, &s2, &s3];
        let groups = compute_spec_groups(&specs);

        assert_eq!(groups.len(), 2);
        // BTreeMap sorts by key, so "crates/writ-py/src/" comes before "src/storage/"
        assert_eq!(groups[0].label, "crates/writ-py/src/");
        assert_eq!(groups[0].specs.len(), 1);
        assert_eq!(groups[1].label, "src/storage/");
        assert_eq!(groups[1].specs.len(), 2);
    }

    #[test]
    fn test_group_specs_all_same_area() {
        let s1 = make_test_spec("S-001", vec!["src/repo.rs"]);
        let s2 = make_test_spec("S-002", vec!["src/config.rs"]);

        let specs: Vec<&writ_core::spec::Spec> = vec![&s1, &s2];
        let groups = compute_spec_groups(&specs);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].label, "src/");
        assert_eq!(groups[0].specs.len(), 2);
    }

    #[test]
    fn test_group_specs_empty_file_scope_goes_to_misc() {
        let s1 = make_test_spec("S-001", vec!["src/repo.rs"]);
        let s2 = make_test_spec("S-002", vec![]);

        let specs: Vec<&writ_core::spec::Spec> = vec![&s1, &s2];
        let groups = compute_spec_groups(&specs);

        assert_eq!(groups.len(), 2);
        // "" sorts before "src/" in BTreeMap
        assert_eq!(groups[0].label, "misc");
        assert_eq!(groups[0].specs.len(), 1);
        assert_eq!(groups[0].specs[0].id, "S-002");
    }

    #[test]
    fn test_group_specs_cross_directory_spec_gets_own_group() {
        // A spec touching files across directories gets grouped by the
        // common prefix of its own files
        let s1 = make_test_spec("S-001", vec!["src/a.rs", "tests/b.rs"]);
        let s2 = make_test_spec("S-002", vec!["src/c.rs", "src/d.rs"]);

        let specs: Vec<&writ_core::spec::Spec> = vec![&s1, &s2];
        let groups = compute_spec_groups(&specs);

        assert_eq!(groups.len(), 2);
        // S-001 has no common prefix → "misc"
        assert_eq!(groups[0].label, "misc");
        assert_eq!(groups[0].specs[0].id, "S-001");
        assert_eq!(groups[1].label, "src/");
        assert_eq!(groups[1].specs[0].id, "S-002");
    }
}

/// `writ repair`: regenerate missing store objects (finding 28).
fn cmd_repair(cwd: &Path, dry_run: bool, format: &str) -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repository::open_from_dir(cwd)?;
    let report = writ_core::repair::repair_store(repo.root(), repo.writ_dir(), dry_run)?;

    if format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
        if !report.is_clean() {
            std::io::Write::flush(&mut std::io::stdout())?;
            process::exit(1);
        }
        return Ok(());
    }
    let verb = if dry_run { "would fix" } else { "fixed" };
    for action in &report.layout {
        println!("layout {verb}: {action}");
    }
    if report.store_scan_skipped {
        println!("dry run: store scan skipped until the layout is fixed; run `writ repair`");
    } else if report.missing.is_empty() && report.unreadable_trees.is_empty() {
        println!("store ok: no referenced objects are missing");
    } else {
        let verb = if dry_run { "recoverable" } else { "recovered" };
        println!("missing: {}", report.missing.len());
        println!("{verb}: {}", report.recovered.len());
        for r in &report.recovered {
            println!("  {}  {}  ({})", &r.hash[..12], r.path, r.source);
        }
        println!("unrecoverable: {}", report.unrecoverable.len());
        for u in &report.unrecoverable {
            println!("  {}  {}  ({})", &u.hash[..12], u.path, u.reason);
            if u.searched_paths.len() > 1 {
                println!("      searched: {}", u.searched_paths.join(", "));
            }
        }
        for t in &report.unreadable_trees {
            println!(
                "unreadable tree: {}  {}  ({})",
                &t.hash[..12],
                t.referenced_as,
                t.reason
            );
        }
        if dry_run && !report.recovered.is_empty() {
            println!("dry run: nothing written; run `writ repair` to write recovered objects");
        }
        let mut lost: Vec<String> = report
            .unrecoverable
            .iter()
            .map(|u| u.hash[..12].to_string())
            .chain(
                report
                    .unreadable_trees
                    .iter()
                    .map(|t| t.hash[..12].to_string()),
            )
            .collect();
        lost.sort();
        lost.dedup();
        if !lost.is_empty() {
            println!("no source can regenerate these; to accept the loss, run:");
            println!("  {}", writ_core::doctor::allow_missing_command(&lost));
            println!(
                "  (adds to .writ/config.toml: {})",
                writ_core::doctor::allow_missing_config_line(&lost)
            );
        }
    }

    // Objects accepted as lost with `writ doctor --allow-missing` do not
    // fail the run.
    let accepted = writ_core::doctor::DoctorConfig::load(repo.writ_dir()).unwrap_or_default();
    let unexcused = report
        .unrecoverable
        .iter()
        .map(|u| u.hash.as_str())
        .chain(report.unreadable_trees.iter().map(|t| t.hash.as_str()))
        .any(|h| !accepted.excuses(h));
    if unexcused {
        std::io::Write::flush(&mut std::io::stdout())?;
        process::exit(1);
    }
    Ok(())
}
