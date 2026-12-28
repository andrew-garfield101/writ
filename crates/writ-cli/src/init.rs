//! Interactive `writ init` flow.
//!
//! Implements the two-phase init flow from the writ-init-spec:
//! Phase 1: Global first-run setup (~/.writ/config)
//! Phase 2: Per-project setup (scan → prompts → config → files → summary)
//!
//! Non-interactive mode (`--yes`) skips all prompts and uses detected defaults.

use colored::Colorize;
use dialoguer::{Confirm, Input, Select};

use writ_core::config::{
    FrameworksConfig, GitConfig, GlobalConfig, InitDefaultValues, InitDefaults, OutputConfig,
    ProjectConfig, ProjectMeta, SecurityConfig, UserConfig, WorkflowConfig,
};
use writ_core::env_scan::{detect_user_name, EnvironmentScan};
use writ_core::hooks::Framework;

/// Options passed from CLI flags to control init behavior.
#[derive(Debug, Clone, Default)]
pub struct InitOptions {
    /// Accept all defaults without prompting.
    pub yes: bool,
    /// Only create .writ/ directory, no framework files.
    pub bare: bool,
    /// Skip git integration even if git repo detected.
    pub no_git: bool,
    /// Skip Claude Code integration.
    pub no_claude: bool,
    /// Skip Codex integration.
    pub no_codex: bool,
    /// Skip generic agent instructions.
    pub no_generic: bool,
    /// Explicit framework list (overrides defaults and --no-* flags).
    pub frameworks: Option<Vec<String>>,
    /// Explicit output format.
    pub format: Option<String>,
    /// Explicit project name.
    pub name: Option<String>,
    /// Re-prompt for project-level settings even if global config exists.
    pub reconfigure: bool,
    /// Output display format: "human" or "json".
    pub output_format: String,
}

/// Result of the interactive init flow, consumed by cmd_init for execution.
#[derive(Debug, Clone)]
pub struct InitPlan {
    pub project_config: ProjectConfig,
    pub enable_claude: bool,
    pub enable_codex: bool,
    pub enable_generic: bool,
    pub scan: EnvironmentScan,
}

// ---------------------------------------------------------------------------
// Phase 1: Global first-run setup
// ---------------------------------------------------------------------------

/// Run global first-run setup if needed. Returns the global config.
/// Skips entirely if ~/.writ/config already exists.
pub fn maybe_global_setup(scan: &EnvironmentScan, opts: &InitOptions) -> GlobalConfig {
    // If global config exists, just load and return it
    if scan.global_config_exists {
        match GlobalConfig::load() {
            Ok(config) => return config,
            Err(e) => {
                eprintln!(
                    "{} could not load global config (~/.writ/config): {}",
                    "warning:".yellow().bold(),
                    e
                );
                eprintln!(
                    "  Using defaults. Fix the file or delete it to re-run first-time setup."
                );
                return GlobalConfig::default();
            }
        }
    }

    if opts.yes {
        // Non-interactive: use detected defaults
        let detected = detect_user_name();
        let config = GlobalConfig {
            user: Some(UserConfig {
                name: Some(detected.name),
            }),
            init: Some(InitDefaults {
                defaults: Some(InitDefaultValues {
                    frameworks: vec!["claude".into(), "codex".into(), "generic".into()],
                }),
            }),
            output: Some(OutputConfig {
                format: Some("toon".into()),
            }),
            workflow: Some(WorkflowConfig {
                commit_mode: Some("user".into()),
                commit_strategy: None,
                stale_timeout: None,
                finish_check: None,
            }),
            watch: None,
        };
        if let Err(e) = config.save() {
            eprintln!("warning: could not save global config: {}", e);
        }
        return config;
    }

    // Interactive global setup
    println!();
    println!(
        "{}",
        "Welcome to writ — AI-native version control for agentic development.".bold()
    );
    println!();
    println!("No global configuration found. Let's set up your preferences.");
    println!("These apply to all your projects. To customize a specific project later,");
    println!(
        "run {} in that project's directory.",
        "writ init --reconfigure".bold(),
    );
    println!();

    // Name detection
    let detected = detect_user_name();
    let name: String = Input::new()
        .with_prompt("Your name (for seal attribution)")
        .default(detected.name.clone())
        .interact_text()
        .unwrap_or(detected.name);

    // Output format selection
    println!();
    let format_options = &["toon", "json", "json-compact"];
    let format_descriptions = &[
        "Token-Oriented Object Notation (20-33% fewer bytes)",
        "Standard JSON (maximum compatibility)",
        "Minified JSON",
    ];
    println!("Default output format for agent context:");
    for (i, (opt, desc)) in format_options.iter().zip(format_descriptions).enumerate() {
        println!("  ({}) {:<15} {}", i + 1, opt, desc);
    }

    let format_idx = Select::new()
        .with_prompt("Choose")
        .items(format_options)
        .default(0)
        .interact()
        .unwrap_or(0);
    let chosen_format = format_options[format_idx].to_string();

    println!(
        "  {} Agents will receive context in {} format by default.",
        "→".green(),
        chosen_format
    );

    // W.23: Workflow mode selection
    println!();
    let mode_options = &["user", "auto"];
    let mode_descriptions = &[
        "You run `writ finish` manually (recommended)",
        "Fully autonomous (CI/pipelines)",
    ];
    println!("Default workflow mode (how completed work becomes git commits):");
    for (i, (opt, desc)) in mode_options.iter().zip(mode_descriptions).enumerate() {
        println!("  ({}) {:<10} {}", i + 1, opt, desc);
    }

    let mode_idx = Select::new()
        .with_prompt("Choose")
        .items(mode_options)
        .default(0)
        .interact()
        .unwrap_or(0);
    let chosen_mode = mode_options[mode_idx].to_string();

    println!("  {} Workflow: {} mode", "→".green(), chosen_mode);

    let config = GlobalConfig {
        user: Some(UserConfig { name: Some(name) }),
        init: Some(InitDefaults {
            defaults: Some(InitDefaultValues {
                frameworks: vec!["claude".into(), "codex".into(), "generic".into()],
            }),
        }),
        output: Some(OutputConfig {
            format: Some(chosen_format),
        }),
        workflow: Some(WorkflowConfig {
            commit_mode: Some(chosen_mode),
            commit_strategy: None,
            stale_timeout: None,
            finish_check: None,
        }),
        watch: None,
    };

    if let Err(e) = config.save() {
        eprintln!("warning: could not save global config: {}", e);
    } else {
        println!();
        println!(
            "Global config written to {}",
            scan.global_config_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "~/.writ/config".into())
        );
    }

    config
}

// ---------------------------------------------------------------------------
// Phase 2: Project setup (interactive flow)
// ---------------------------------------------------------------------------

/// Run the full interactive init flow and return a plan.
///
/// # Note
/// Interactive mode (the default) requires a TTY — `dialoguer` prompts will
/// fail or behave unexpectedly when stdin is piped. Use `--yes` for
/// non-interactive / CI environments.
pub fn plan_init(opts: &InitOptions) -> Result<InitPlan, Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let scan = EnvironmentScan::scan(&cwd);

    // Phase 1: global setup (if needed)
    let fresh_global = !scan.global_config_exists;
    let global_config = maybe_global_setup(&scan, opts);

    // Skip format/workflow prompts when:
    // - Global config was just created this run (user already chose them), OR
    // - Global config existed and user didn't pass --reconfigure
    // Only re-ask when --reconfigure is explicitly set.
    let skip_project_overrides = !opts.reconfigure;

    // Phase 2 begins: display scan results (I.6)
    if opts.output_format != "json" {
        display_scan_results(&scan);
    }

    // When global config already existed, show what saved preferences we're using.
    if !fresh_global && !opts.yes && !opts.reconfigure && opts.output_format != "json" {
        let fmt = global_config.output_format().unwrap_or("toon");
        let mode = global_config.commit_mode().unwrap_or("user");
        println!();
        println!(
            "  {} Using saved preferences: format={}, workflow={}",
            "→".green(),
            fmt.bold(),
            mode.bold(),
        );
        println!(
            "  {} Run {} to override for this project.",
            "·".dimmed(),
            "writ init --reconfigure".bold(),
        );
    }

    // Handle already-initialized case (I.6)
    if scan.writ_already_initialized {
        if opts.yes {
            // LE-4: Log reinit notice so CI logs show what happened
            if opts.output_format != "json" {
                eprintln!(
                    "{} Reinitializing (--yes, preserving seals)",
                    "notice:".cyan().bold()
                );
            }
        } else {
            let reinit = Confirm::new()
                .with_prompt("Writ already initialized. Reinitialize? (preserves existing seals)")
                .default(false)
                .interact()
                .unwrap_or(false);
            if !reinit {
                return Err("Init cancelled — writ already initialized.".into());
            }
        }
    }

    // Git integration (I.7)
    let enable_git = resolve_git(&scan, opts);

    // Agent framework selection (I.8)
    let (enable_claude, enable_codex, enable_generic) =
        resolve_frameworks(&scan, &global_config, opts);

    // Output format (I.9) — skip if user just set it in global setup
    let output_format = if skip_project_overrides {
        global_config.output_format().unwrap_or("toon").to_string()
    } else {
        resolve_output_format(&global_config, opts)
    };

    // W.24: Workflow mode — skip if user just set it in global setup
    let workflow_mode = if skip_project_overrides {
        global_config.commit_mode().unwrap_or("user").to_string()
    } else {
        resolve_workflow_mode(&global_config, opts)
    };

    // Project name
    let project_name = opts
        .name
        .clone()
        .unwrap_or_else(|| scan.project_name.clone());

    // Build project config
    let project_config = ProjectConfig {
        project: Some(ProjectMeta {
            name: Some(project_name),
            initialized: Some(chrono::Utc::now()),
        }),
        git: Some(GitConfig {
            enabled: enable_git,
            baseline_ref: if enable_git {
                scan.git_head_full.clone()
            } else {
                None
            },
        }),
        frameworks: Some(FrameworksConfig {
            claude: Some(enable_claude),
            codex: Some(enable_codex),
            generic: Some(enable_generic),
            extra: Default::default(),
        }),
        output: Some(OutputConfig {
            format: Some(output_format.clone()),
        }),
        security: Some(SecurityConfig {
            scope_enforcement: true,
            claim_enforcement: None,
        }),
        workflow: Some(WorkflowConfig {
            commit_mode: Some(workflow_mode),
            commit_strategy: None,
            stale_timeout: None,
            finish_check: None,
        }),
        auto: None,
        workspace: None,
        watch: None,
        doctor: None,
        hooks: None,
        seal: None,
        store: None,
        worktree: None,
        notes: None,
    };

    // Summary and confirmation (I.10)
    if !opts.yes && opts.output_format != "json" {
        display_summary(
            &scan,
            &project_config,
            enable_claude,
            enable_codex,
            enable_generic,
        );

        let proceed = Confirm::new()
            .with_prompt("Proceed?")
            .default(true)
            .interact()
            .unwrap_or(true);
        if !proceed {
            return Err("Init cancelled by user.".into());
        }
    }

    Ok(InitPlan {
        project_config,
        enable_claude,
        enable_codex,
        enable_generic,
        scan,
    })
}

// ---------------------------------------------------------------------------
// I.6: Display scan results
// ---------------------------------------------------------------------------

fn display_scan_results(scan: &EnvironmentScan) {
    println!();
    println!(
        "Initializing writ in {}",
        scan.path.display().to_string().bold()
    );
    println!();
    println!("Scanning environment...");

    // Git
    if scan.git_detected {
        let display = scan.git_display().unwrap_or_default();
        println!("  {} Git repository detected ({})", "✓".green(), display);
        if scan.git_dirty {
            println!(
                "  {} {} uncommitted change(s)",
                "⚠".yellow(),
                scan.git_dirty_count
            );
        }
    } else {
        println!("  {} No git repository detected", "·".dimmed());
    }

    // Writ state
    if scan.writ_already_initialized {
        println!(
            "  {} Writ already initialized in this directory",
            "⚠".yellow()
        );
        if scan.writ_has_legacy_settings {
            println!(
                "  {} Legacy settings.json found (will migrate to config.toml)",
                "·".dimmed()
            );
        }
    }

    // Frameworks (finding 230): what was detected, and from what.
    println!(
        "  {}",
        framework_detection_line(scan, Framework::ClaudeCode)
    );
    println!("  {}", framework_detection_line(scan, Framework::Codex));

    // Project name
    println!(
        "  {} Project: {} (from {})",
        "·".dimmed(),
        scan.project_name.bold(),
        scan.project_name_source
    );
}

// ---------------------------------------------------------------------------
// Finding 230: say what was detected, and why each tool's files are written
// ---------------------------------------------------------------------------

/// The display name and the files that would show the tool is in use.
fn framework_words(fw: Framework) -> (&'static str, &'static str) {
    match fw {
        Framework::ClaudeCode => ("Claude Code", "no CLAUDE.md or .claude/"),
        Framework::Codex => ("Codex", "no AGENTS.md or .codex/"),
        _ => ("Agent tool", "nothing found"),
    }
}

fn framework_detection(scan: &EnvironmentScan, fw: Framework) -> Option<Vec<String>> {
    scan.frameworks
        .iter()
        .find(|f| f.framework == fw && f.detected)
        .map(|f| f.indicators.clone())
}

/// "Claude Code: detected (.claude/)" or "Claude Code: not detected (no
/// CLAUDE.md or .claude/)".
pub fn framework_detection_line(scan: &EnvironmentScan, fw: Framework) -> String {
    let (name, absent) = framework_words(fw);
    match framework_detection(scan, fw) {
        Some(found) => format!("{} {name}: detected ({})", "✓".green(), found.join(", ")),
        None => format!("{} {name}: not detected ({absent})", "·".dimmed()),
    }
}

/// Why init writes a tool's files: it was detected, or it is on by default
/// and `skip_flag` turns it off.
pub fn framework_write_reason(scan: &EnvironmentScan, fw: Framework, skip_flag: &str) -> String {
    if framework_detection(scan, fw).is_some() {
        "because it was detected".to_string()
    } else {
        format!("because it is on by default; {skip_flag} skips it")
    }
}

// ---------------------------------------------------------------------------
// I.7: Git integration prompt
// ---------------------------------------------------------------------------

fn resolve_git(scan: &EnvironmentScan, opts: &InitOptions) -> bool {
    if opts.no_git {
        return false;
    }

    if opts.yes {
        return scan.git_detected;
    }

    if scan.git_detected {
        // Git present — ask whether to use it
        println!();
        println!(
            "{}",
            "── Git Integration ─────────────────────────────────".dimmed()
        );
        let display = scan.git_display().unwrap_or_default();
        println!("Git repository found ({}).", display);

        Confirm::new()
            .with_prompt("Use git alongside writ for agentic development?")
            .default(true)
            .interact()
            .unwrap_or(true)
    } else {
        // No git — offer to initialize
        println!();
        println!(
            "{}",
            "── Git Integration ─────────────────────────────────".dimmed()
        );
        println!("No git repository detected.");
        println!("Writ works standalone but works best alongside git for pushing to remotes.");

        let options = &[
            "Initialize git here too (runs git init)",
            "Use writ without git",
        ];
        let choice = Select::new()
            .with_prompt("Choose")
            .items(options)
            .default(0)
            .interact()
            .unwrap_or(1);

        if choice == 0 {
            // Run git init
            match std::process::Command::new("git")
                .arg("init")
                .current_dir(&scan.path)
                .output()
            {
                Ok(output) if output.status.success() => {
                    println!("  {} git init complete", "✓".green());
                    true
                }
                Ok(output) => {
                    eprintln!(
                        "  {} git init failed: {}",
                        "✗".red(),
                        String::from_utf8_lossy(&output.stderr).trim()
                    );
                    false
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!(
                        "  {} git is not installed or not on PATH. Install git and try again.",
                        "✗".red()
                    );
                    false
                }
                Err(e) => {
                    eprintln!("  {} failed to run git: {}", "✗".red(), e);
                    false
                }
            }
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// I.8: Agent framework selection prompt
// ---------------------------------------------------------------------------

fn resolve_frameworks(
    _scan: &EnvironmentScan,
    global: &GlobalConfig,
    opts: &InitOptions,
) -> (bool, bool, bool) {
    if opts.bare {
        return (false, false, false);
    }

    // Explicit --frameworks flag overrides everything
    if let Some(ref fw_list) = opts.frameworks {
        return (
            fw_list.iter().any(|f| f == "claude"),
            fw_list.iter().any(|f| f == "codex"),
            fw_list.iter().any(|f| f == "generic"),
        );
    }

    // Apply --no-* flags
    let default_claude = !opts.no_claude;
    let default_codex = !opts.no_codex;
    let default_generic = !opts.no_generic;

    if opts.yes {
        return (default_claude, default_codex, default_generic);
    }

    // Get defaults from global config
    let global_frameworks = global
        .init
        .as_ref()
        .and_then(|i| i.defaults.as_ref())
        .map(|d| &d.frameworks);

    let mut claude = global_frameworks
        .map(|f| f.iter().any(|x| x == "claude"))
        .unwrap_or(true)
        && default_claude;
    let mut codex = global_frameworks
        .map(|f| f.iter().any(|x| x == "codex"))
        .unwrap_or(true)
        && default_codex;
    let mut generic = global_frameworks
        .map(|f| f.iter().any(|x| x == "generic"))
        .unwrap_or(true)
        && default_generic;

    println!();
    println!(
        "{}",
        "── Agent Frameworks ────────────────────────────────".dimmed()
    );
    println!("Configure writ for which agent frameworks?");

    loop {
        println!("  [{}] 1. Claude Code", if claude { "✓" } else { " " });
        println!(
            "  [{}] 2. Codex / OpenAI agents",
            if codex { "✓" } else { " " }
        );
        println!(
            "  [{}] 3. Generic / custom agents",
            if generic { "✓" } else { " " }
        );

        let input: String = Input::new()
            .with_prompt("Press enter to accept, or type number to toggle")
            .default(String::new())
            .allow_empty(true)
            .interact_text()
            .unwrap_or_default();

        let trimmed = input.trim();
        if trimmed.is_empty() {
            break;
        }

        for ch in trimmed.chars() {
            match ch {
                '1' => claude = !claude,
                '2' => codex = !codex,
                '3' => generic = !generic,
                _ => {}
            }
        }
    }

    (claude, codex, generic)
}

// ---------------------------------------------------------------------------
// I.9: Output format selection prompt
// ---------------------------------------------------------------------------

fn resolve_output_format(global: &GlobalConfig, opts: &InitOptions) -> String {
    // Explicit --format flag
    if let Some(ref fmt) = opts.format {
        return fmt.clone();
    }

    if opts.yes {
        // Use global config or default to toon
        return global.output_format().unwrap_or("toon").to_string();
    }

    let global_format = global.output_format();

    if let Some(fmt) = global_format {
        // Global format exists — offer to override
        println!();
        println!(
            "{}",
            "── Output Format ───────────────────────────────────".dimmed()
        );
        println!(
            "Context output format for agents: {} (from global config)",
            fmt.bold()
        );

        let input: String = Input::new()
            .with_prompt("Override for this project? [enter to keep / type format name]")
            .default(String::new())
            .allow_empty(true)
            .interact_text()
            .unwrap_or_default();

        let trimmed = input.trim();
        if trimmed.is_empty() {
            fmt.to_string()
        } else if writ_core::format::is_valid_format(trimmed) {
            trimmed.to_string()
        } else {
            eprintln!("Unknown format '{}', keeping '{}'", trimmed, fmt);
            fmt.to_string()
        }
    } else {
        // No global format — show full selection
        println!();
        println!(
            "{}",
            "── Output Format ───────────────────────────────────".dimmed()
        );
        println!("writ can output context in multiple formats. For LLM agents, TOON uses 20-33%");
        println!("fewer bytes than JSON with identical information.");

        let options = &[
            "toon          Token-Oriented Object Notation (recommended for agents)",
            "json          Standard JSON (maximum compatibility)",
            "json-compact  Minified JSON",
        ];

        let choice = Select::new()
            .with_prompt("Choose")
            .items(options)
            .default(0)
            .interact()
            .unwrap_or(0);

        match choice {
            0 => "toon".into(),
            1 => "json".into(),
            2 => "json-compact".into(),
            _ => "toon".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// W.24: Workflow mode prompt (per-project override)
// ---------------------------------------------------------------------------

fn resolve_workflow_mode(global: &GlobalConfig, opts: &InitOptions) -> String {
    if opts.yes {
        // Use global config or default to "user".
        return global.commit_mode().unwrap_or("user").to_string();
    }

    let global_mode = global.commit_mode();

    if let Some(mode) = global_mode {
        // Global mode exists — offer to override.
        println!();
        println!(
            "{}",
            "── Workflow Mode ───────────────────────────────────".dimmed()
        );
        println!(
            "How should completed work become git commits? {} (from global config)",
            mode.bold()
        );

        let input: String = Input::new()
            .with_prompt("Override for this project? [enter to keep / type mode name]")
            .default(String::new())
            .allow_empty(true)
            .interact_text()
            .unwrap_or_default();

        let trimmed = input.trim();
        if trimmed.is_empty() {
            mode.to_string()
        } else if writ_core::config::is_valid_commit_mode(trimmed) {
            trimmed.to_string()
        } else {
            eprintln!("Unknown mode '{}', keeping '{}'", trimmed, mode);
            mode.to_string()
        }
    } else {
        // No global mode — show full selection.
        println!();
        println!(
            "{}",
            "── Workflow Mode ───────────────────────────────────".dimmed()
        );
        println!("How should completed work become git commits?");

        let options = &[
            "user      You run `writ finish` manually (recommended)",
            "auto      Fully autonomous (CI/pipelines)",
        ];

        let choice = Select::new()
            .with_prompt("Choose")
            .items(options)
            .default(0)
            .interact()
            .unwrap_or(0);

        match choice {
            0 => "user".into(),
            1 => "auto".into(),
            _ => "user".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// I.10: Summary display and confirmation
// ---------------------------------------------------------------------------

fn display_summary(
    scan: &EnvironmentScan,
    config: &ProjectConfig,
    claude: bool,
    codex: bool,
    generic: bool,
) {
    println!();
    println!(
        "{}",
        "── Summary ─────────────────────────────────────────".dimmed()
    );
    println!("Will create:");
    println!("  {:<40} writ state directory", ".writ/");
    println!("  {:<40} project configuration", ".writ/config.toml");

    if generic {
        println!(
            "  {:<40} generic agent instructions",
            ".writ/AGENT_INSTRUCTIONS.md"
        );
    }

    if claude {
        println!(
            "  {:<40} {} skills (auto-invoke enabled)",
            ".claude/skills/writ-*/",
            writ_core::skills::SKILL_TEMPLATES.len()
        );
        println!(
            "  {:<40} {} slash commands",
            ".claude/commands/writ-*.md",
            writ_core::slash_commands::SLASH_COMMAND_TEMPLATES.len()
        );
        println!(
            "  {:<40} MCP server for native tool integration",
            ".mcp.json"
        );

        if scan.claude_md_exists {
            println!("  {:<40} append writ section (file exists)", "CLAUDE.md");
        } else {
            println!("  {:<40} agent workflow (new file)", "CLAUDE.md");
        }
    }

    if codex {
        if scan.agents_md_exists {
            println!("  {:<40} append writ section (file exists)", "AGENTS.md");
        } else {
            println!("  {:<40} codex workflow (new file)", "AGENTS.md");
        }
    }

    if scan.git_detected || config.git.as_ref().map(|g| g.enabled).unwrap_or(false) {
        println!("  {:<40} append .writ/ entry", ".gitignore");
    }

    let format = config.output_format().unwrap_or("json");
    println!();
    println!("Output format: {} (token-optimized)", format.bold());

    // W.25: Show workflow mode in summary.
    let mode = config.commit_mode().unwrap_or("user");
    let mode_desc = match mode {
        "user" => "run `writ finish` to promote completed work to git",
        "auto" => "fully autonomous commits",
        _ => "",
    };
    println!("Workflow: {} mode ({})", mode.bold(), mode_desc);
    println!();
}

// ---------------------------------------------------------------------------
// Rerun: keep the existing config (finding 82)
// ---------------------------------------------------------------------------

/// True when a flag asked to change which frameworks are enabled.
fn frameworks_flagged(opts: &InitOptions) -> bool {
    opts.bare || opts.frameworks.is_some() || opts.no_claude || opts.no_codex || opts.no_generic
}

/// On a rerun, keep `.writ/config.toml` as it is and change only what a
/// flag on this command asked for: `--frameworks`/`--no-*`/`--bare` set
/// `[frameworks]`, `--no-git` sets `[git] enabled`, `--format` sets
/// `[output] format`, `--name` sets `[project] name`, and `--reconfigure`
/// writes the format and workflow answers. `[project] initialized`, the
/// git baseline, unknown tables and comments are never touched.
///
/// Returns the new text and the frameworks to install hooks for: the
/// flagged values, else the existing config's (missing keys take the
/// plan's default).
pub fn rerun_config(
    existing: &str,
    planned: [bool; 3],
    planned_config: &ProjectConfig,
    opts: &InitOptions,
) -> (String, [bool; 3]) {
    let parsed = writ_core::config::parse_project_config(existing);
    let mut text = existing.to_string();
    let b = |v: bool| if v { "true" } else { "false" };
    let enables = if frameworks_flagged(opts) {
        for (key, v) in ["claude", "codex", "generic"].iter().zip(planned) {
            text = writ_core::config::set_toml_key(
                &text,
                "frameworks",
                key,
                &format!("{key} = {}", b(v)),
            );
        }
        planned
    } else {
        let fw = parsed.as_ref().and_then(|c| c.frameworks.clone());
        let get = |v: Option<bool>, d: bool| v.unwrap_or(d);
        match fw {
            Some(f) => [
                get(f.claude, planned[0]),
                get(f.codex, planned[1]),
                get(f.generic, planned[2]),
            ],
            None => planned,
        }
    };
    let quoted = writ_core::config::toml_string;
    if opts.no_git {
        text = writ_core::config::set_toml_key(&text, "git", "enabled", "enabled = false");
    }
    if let Some(fmt) = &opts.format {
        text = writ_core::config::set_toml_key(
            &text,
            "output",
            "format",
            &format!("format = {}", quoted(fmt)),
        );
    }
    if let Some(name) = &opts.name {
        text = writ_core::config::set_toml_key(
            &text,
            "project",
            "name",
            &format!("name = {}", quoted(name)),
        );
    }
    if opts.reconfigure {
        if let Some(fmt) = planned_config.output_format() {
            text = writ_core::config::set_toml_key(
                &text,
                "output",
                "format",
                &format!("format = {}", quoted(fmt)),
            );
        }
        if let Some(mode) = planned_config.commit_mode() {
            text = writ_core::config::set_toml_key(
                &text,
                "workflow",
                "commit_mode",
                &format!("commit_mode = {}", quoted(mode)),
            );
        }
    }
    (text, enables)
}

#[cfg(test)]
mod rerun_tests {
    use super::*;

    const CUSTOM: &str = r#"# my notes
[project]
name = "mine"
initialized = "2026-01-01T00:00:00Z"

[git]
enabled = true
baseline_ref = "abc123"

[frameworks]
claude = true
codex = false
generic = false

[security]
scope_enforcement = false

[workflow]
commit_mode = "auto"

[doctor]
# lost in the gc incident
allow_missing = ["ae01d21c123e"]

[future_table]
x = 1
"#;

    fn run(opts: &InitOptions) -> (String, [bool; 3]) {
        let planned = [!opts.no_claude, !opts.no_codex, !opts.no_generic];
        rerun_config(CUSTOM, planned, &ProjectConfig::default(), opts)
    }

    #[test]
    fn plain_rerun_keeps_config_byte_for_byte() {
        let opts = InitOptions {
            yes: true,
            ..Default::default()
        };
        let (text, enables) = run(&opts);
        assert_eq!(text, CUSTOM);
        assert_eq!(enables, [true, false, false]);
    }

    #[test]
    fn flagged_rerun_changes_only_the_flagged_keys() {
        let opts = InitOptions {
            yes: true,
            no_generic: true,
            no_codex: true,
            format: Some("json".into()),
            ..Default::default()
        };
        let (text, enables) = run(&opts);
        assert_eq!(enables, [true, false, false]);
        assert_eq!(text, format!("{CUSTOM}\n[output]\nformat = \"json\"\n"));
    }
}
