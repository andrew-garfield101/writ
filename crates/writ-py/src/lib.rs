//! Python bindings for writ — AI-native version control.
//!
//! Exposes the full writ-core API to Python via PyO3.
//! Return types are Python dicts (via pythonize) for maximum
//! agent/LLM friendliness.

use std::path::PathBuf;

use pyo3::prelude::*;

use writ_core::context::{ContextFilter, ContextLimits, ContextOutput, ContextScope};
use writ_core::seal::{AgentIdentity, TaskStatus, Verification};
use writ_core::spec::{Spec, SpecUpdate};

// ---------------------------------------------------------------------------
// Error handling
// ---------------------------------------------------------------------------

pyo3::create_exception!(writ, WritError, pyo3::exceptions::PyException);

/// Convert a writ_core::WritError into a PyErr.
fn writ_err(err: writ_core::WritError) -> PyErr {
    WritError::new_err(err.to_string())
}

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[pyclass(name = "AgentType", eq, eq_int)]
#[derive(Clone, PartialEq)]
pub enum PyAgentType {
    Human = 0,
    Agent = 1,
}

#[pyclass(name = "TaskStatus", eq, eq_int)]
#[derive(Clone, PartialEq)]
pub enum PyTaskStatus {
    InProgress = 0,
    Complete = 1,
    Blocked = 2,
}

#[pyclass(name = "SpecStatus", eq, eq_int)]
#[derive(Clone, PartialEq)]
pub enum PySpecStatus {
    Pending = 0,
    InProgress = 1,
    Complete = 2,
    Blocked = 3,
}

// ---------------------------------------------------------------------------
// Enum conversion helpers
// ---------------------------------------------------------------------------

fn parse_agent_type(s: &str) -> PyResult<writ_core::seal::AgentType> {
    match s.to_lowercase().as_str() {
        "human" => Ok(writ_core::seal::AgentType::Human),
        "agent" => Ok(writ_core::seal::AgentType::Agent),
        other => Err(WritError::new_err(format!(
            "unknown agent type: '{other}' (expected 'human' or 'agent')"
        ))),
    }
}

/// The acting agent for a binding call, through the core resolver (S.3):
/// explicit `agent_id` > `WRIT_AGENT_ID` > `default_agent` setting > "human".
/// Framework session variables are not consulted: a library caller inside a
/// Claude Code session is not necessarily that session's agent.
/// `agent_type` defaults to human for "human" and agent otherwise.
fn resolve_py_agent(
    repo: &writ_core::Repository,
    agent_id: Option<&str>,
    agent_type: Option<&str>,
) -> PyResult<AgentIdentity> {
    let default_agent = repo.settings().default_agent.clone();
    let id = writ_core::agent::resolve_agent_id(agent_id, default_agent.as_deref(), false).id;
    let agent_type = match agent_type {
        Some(t) => parse_agent_type(t)?,
        None if id == "human" => writ_core::seal::AgentType::Human,
        None => writ_core::seal::AgentType::Agent,
    };
    Ok(AgentIdentity { id, agent_type })
}

/// Finding 257: the spec a binding seal names, resolved the way the CLI's
/// `--spec` resolves it (id, id prefix, slug). An id with no record is
/// refused with "spec not found"; a record that cannot be read is named
/// with its error (227). The seal never runs in either case.
fn resolve_seal_spec(repo: &writ_core::Repository, input: &str) -> PyResult<String> {
    repo.resolve_spec(input).map(|s| s.id).map_err(writ_err)
}

fn parse_task_status(s: &str) -> PyResult<TaskStatus> {
    match s.to_lowercase().as_str() {
        "in-progress" | "inprogress" | "in_progress" => Ok(TaskStatus::InProgress),
        "complete" | "completed" => Ok(TaskStatus::Complete),
        "blocked" => Ok(TaskStatus::Blocked),
        other => Err(WritError::new_err(format!(
            "unknown task status: '{other}' (expected 'in-progress', 'complete', or 'blocked')"
        ))),
    }
}

fn parse_spec_status(s: &str) -> PyResult<writ_core::spec::SpecStatus> {
    s.parse::<writ_core::spec::SpecStatus>()
        .map_err(WritError::new_err)
}

// ---------------------------------------------------------------------------
// Serde → Python dict helper
// ---------------------------------------------------------------------------

fn to_pydict<T: serde::Serialize + ?Sized>(py: Python, value: &T) -> PyResult<PyObject> {
    let obj = pythonize::pythonize(py, value).map_err(|e| WritError::new_err(e.to_string()))?;
    Ok(obj.unbind())
}

/// Format seals as a string using the given formatter, or return a Python dict.
fn format_seals(py: Python, seals: &[writ_core::seal::Seal], format: &str) -> PyResult<PyObject> {
    match format {
        "dict" => to_pydict(py, seals),
        "json" | "json-compact" | "toon" => {
            let formatter = writ_core::format::formatter_for(format)
                .ok_or_else(|| WritError::new_err(format!("unknown format: '{format}'")))?;
            let output = formatter
                .format_seal_log(seals)
                .map_err(|e| WritError::new_err(e.to_string()))?;
            Ok(pyo3::types::PyString::new(py, &output).into_any().unbind())
        }
        other => Err(WritError::new_err(format!(
            "unknown format: '{other}' (expected 'dict', 'json', 'json-compact', or 'toon')"
        ))),
    }
}

/// Format a diff output as a string using the given formatter, or return a Python dict.
fn format_diff(py: Python, diff: &writ_core::diff::DiffOutput, format: &str) -> PyResult<PyObject> {
    match format {
        "dict" => to_pydict(py, diff),
        "json" | "json-compact" | "toon" => {
            let formatter = writ_core::format::formatter_for(format)
                .ok_or_else(|| WritError::new_err(format!("unknown format: '{format}'")))?;
            let output = formatter
                .format_diff(diff)
                .map_err(|e| WritError::new_err(e.to_string()))?;
            Ok(pyo3::types::PyString::new(py, &output).into_any().unbind())
        }
        other => Err(WritError::new_err(format!(
            "unknown format: '{other}' (expected 'dict', 'json', 'json-compact', or 'toon')"
        ))),
    }
}

/// Format a status output as a string using the given formatter, or return a Python dict.
fn format_status(
    py: Python,
    status: &writ_core::status::StatusOutput,
    format: &str,
) -> PyResult<PyObject> {
    match format {
        "dict" => to_pydict(py, status),
        "json" | "json-compact" | "toon" => {
            let formatter = writ_core::format::formatter_for(format)
                .ok_or_else(|| WritError::new_err(format!("unknown format: '{format}'")))?;
            let output = formatter
                .format_status(status)
                .map_err(|e| WritError::new_err(e.to_string()))?;
            Ok(pyo3::types::PyString::new(py, &output).into_any().unbind())
        }
        other => Err(WritError::new_err(format!(
            "unknown format: '{other}' (expected 'dict', 'json', 'json-compact', or 'toon')"
        ))),
    }
}

/// Format specs as a string using the given formatter, or return a Python dict.
fn format_specs(py: Python, specs: &[writ_core::spec::Spec], format: &str) -> PyResult<PyObject> {
    match format {
        "dict" => to_pydict(py, specs),
        "json" | "json-compact" | "toon" => {
            let formatter = writ_core::format::formatter_for(format)
                .ok_or_else(|| WritError::new_err(format!("unknown format: '{format}'")))?;
            let output = formatter
                .format_spec_list(specs)
                .map_err(|e| WritError::new_err(e.to_string()))?;
            Ok(pyo3::types::PyString::new(py, &output).into_any().unbind())
        }
        other => Err(WritError::new_err(format!(
            "unknown format: '{other}' (expected 'dict', 'json', 'json-compact', or 'toon')"
        ))),
    }
}

#[derive(serde::Serialize)]
struct SealResult {
    #[serde(flatten)]
    seal: writ_core::seal::Seal,
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict_warning: Option<writ_core::repo::SealConflictWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_scope_warning: Option<writ_core::repo::FileScopeWarning>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hints: Vec<String>,
    /// Pending files the default seal scope left out, with reasons (S.1).
    #[serde(skip_serializing_if = "Option::is_none")]
    left_out: Option<writ_core::seal_scope::SealScope>,
}

/// Return value of `spec_done`: the spec plus what the final seal did.
#[derive(serde::Serialize)]
struct SpecDoneResult {
    #[serde(flatten)]
    spec: writ_core::spec::Spec,
    final_seal: Option<SealResult>,
    hints: Vec<String>,
}

fn build_seal_result(
    repo: &writ_core::Repository,
    seal: writ_core::seal::Seal,
    conflict_warning: Option<writ_core::repo::SealConflictWarning>,
    scope: Option<writ_core::seal_scope::SealScope>,
    done: bool,
) -> SealResult {
    let file_scope_warning = seal.spec_id.as_ref().and_then(|sid| {
        let changed: Vec<String> = seal.changes.iter().map(|c| c.path.clone()).collect();
        repo.check_file_scope(sid, &changed)
    });

    let mut hints = Vec::new();

    if let Some(ref w) = file_scope_warning {
        hints.push(format!(
            "SCOPE: {} file(s) outside spec '{}' scope: {}",
            w.out_of_scope_files.len(),
            w.spec_id,
            w.out_of_scope_files
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }

    if seal.changes.is_empty() && !seal.summary.is_empty() {
        hints.push(
            "GHOST_WORK: 0 file changes detected but summary is non-empty. \
             Another agent may have sealed overlapping files first. \
             Check `writ context` for file ownership."
                .to_string(),
        );
    }

    let left_out = scope.filter(|s| s.has_left_out());
    if let (Some(scope), Some(sid)) = (&left_out, seal.spec_id.as_deref()) {
        hints.extend(scope.hint_lines(&seal.summary, sid, &seal.agent.id, done));
    }

    SealResult {
        seal,
        conflict_warning,
        file_scope_warning,
        hints,
        left_out,
    }
}

// ---------------------------------------------------------------------------
// Repository wrapper
// ---------------------------------------------------------------------------

#[pyclass(name = "Repository")]
pub struct PyRepository {
    inner: writ_core::Repository,
}

#[pymethods]
impl PyRepository {
    /// Initialize a new writ repository.
    #[staticmethod]
    fn init(path: &str) -> PyResult<Self> {
        let p = PathBuf::from(path);
        let inner = writ_core::Repository::init(&p).map_err(writ_err)?;
        Ok(PyRepository { inner })
    }

    /// Open an existing writ repository.
    #[staticmethod]
    fn open(path: &str) -> PyResult<Self> {
        let p = PathBuf::from(path);
        // Findings 267, 268: the CLI's discovery rule.
        let mut inner = writ_core::Repository::open_from_dir(&p).map_err(writ_err)?;
        // Ruling 181/183: the Python surface is agent-facing.
        inner.enable_survival_checks();
        Ok(PyRepository { inner })
    }

    /// One-command setup: init + detect git + import baseline.
    #[staticmethod]
    fn install(py: Python, path: &str) -> PyResult<PyObject> {
        let p = PathBuf::from(path);
        let result = writ_core::Repository::init_project(&p).map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Get working directory state as a dict.
    fn state(&self, py: Python) -> PyResult<PyObject> {
        let state = self.inner.state().map_err(writ_err)?;
        to_pydict(py, &state)
    }

    /// Create a seal from current changes.
    ///
    /// If `paths` is provided, only seal matching files (selective seal).
    /// Otherwise seals all changes.
    ///
    /// Automatic conflict detection: if `context()` was called before this
    /// seal, the HEAD recorded at that time is used to check whether another
    /// agent sealed in between. If so, the returned dict includes a
    /// `conflict_warning` field with details.
    #[pyo3(signature = (summary, agent_id=None, agent_type=None, spec_id=None, status="in-progress", paths=None, tests_passed=None, tests_failed=None, linted=false, allow_empty=false))]
    #[allow(clippy::too_many_arguments)]
    fn seal(
        &self,
        py: Python,
        summary: &str,
        agent_id: Option<&str>,
        agent_type: Option<&str>,
        spec_id: Option<String>,
        status: &str,
        paths: Option<Vec<String>>,
        tests_passed: Option<u32>,
        tests_failed: Option<u32>,
        linted: bool,
        allow_empty: bool,
    ) -> PyResult<PyObject> {
        let agent = resolve_py_agent(&self.inner, agent_id, agent_type)?;
        let agent_id = agent.id.as_str();
        let task_status = parse_task_status(status)?;
        let verification = Verification {
            tests_passed,
            tests_failed,
            linted,
        };

        // SK.3b: Auto-scope spec_id when omitted and agent is not "human".
        // Finding 257: an explicit spec_id resolves like the CLI's --spec,
        // so an unknown id is refused ("spec not found") and an unreadable
        // record is named (227); nothing is written either way.
        let spec_id = match spec_id {
            Some(id) => Some(resolve_seal_spec(&self.inner, &id)?),
            None if agent_id != "human" => self.inner.resolve_spec_for_agent(None, agent_id).ok(),
            None => None,
        };

        // Check if context() recorded a HEAD for automatic conflict detection.
        let tracked_head = self.inner.last_context_head();

        if let Some(ref p) = paths {
            let seal = self
                .inner
                .seal_paths(
                    agent,
                    summary.to_string(),
                    spec_id,
                    task_status,
                    verification,
                    p,
                    allow_empty,
                )
                .map_err(writ_err)?;
            self.inner.clear_context_head();
            let result = build_seal_result(&self.inner, seal, None, None, false);
            to_pydict(py, &result)
        } else if tracked_head.is_some() {
            let (seal, warning, scope) = self
                .inner
                .seal_with_check_scoped(
                    agent,
                    summary.to_string(),
                    spec_id,
                    task_status,
                    verification,
                    allow_empty,
                    tracked_head,
                )
                .map_err(writ_err)?;
            self.inner.clear_context_head();
            let result = build_seal_result(&self.inner, seal, warning, scope, false);
            to_pydict(py, &result)
        } else {
            let (seal, scope) = self
                .inner
                .seal_scoped(
                    agent,
                    summary.to_string(),
                    spec_id,
                    task_status,
                    verification,
                    allow_empty,
                    writ_core::seal_scope::ScopeMode::Seal,
                )
                .map_err(writ_err)?;
            let result = build_seal_result(&self.inner, seal, None, scope, false);
            to_pydict(py, &result)
        }
    }

    /// Seal with optimistic conflict detection.
    ///
    /// Returns a dict with `seal` and optional `conflict_warning`.
    #[pyo3(signature = (summary, agent_id=None, agent_type=None, spec_id=None, status="in-progress", tests_passed=None, tests_failed=None, linted=false, allow_empty=false, expected_head=None))]
    #[allow(clippy::too_many_arguments)]
    fn seal_with_check(
        &self,
        py: Python,
        summary: &str,
        agent_id: Option<&str>,
        agent_type: Option<&str>,
        spec_id: Option<String>,
        status: &str,
        tests_passed: Option<u32>,
        tests_failed: Option<u32>,
        linted: bool,
        allow_empty: bool,
        expected_head: Option<String>,
    ) -> PyResult<PyObject> {
        let agent = resolve_py_agent(&self.inner, agent_id, agent_type)?;
        let task_status = parse_task_status(status)?;
        let verification = Verification {
            tests_passed,
            tests_failed,
            linted,
        };
        let spec_id = spec_id
            .map(|id| resolve_seal_spec(&self.inner, &id))
            .transpose()?;

        let (seal, warning, scope) = self
            .inner
            .seal_with_check_scoped(
                agent,
                summary.to_string(),
                spec_id,
                task_status,
                verification,
                allow_empty,
                expected_head,
            )
            .map_err(writ_err)?;

        let result = build_seal_result(&self.inner, seal, warning, scope, false);
        to_pydict(py, &result)
    }

    /// Get seal history (newest first).
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (limit=None, format="dict"))]
    fn log(&self, py: Python, limit: Option<usize>, format: &str) -> PyResult<PyObject> {
        let mut seals = self.inner.log().map_err(writ_err)?;
        if let Some(n) = limit {
            seals.truncate(n);
        }
        format_seals(py, &seals, format)
    }

    /// Get the seal chain for a specific spec, walking from its tip.
    ///
    /// The chain includes ancestor seals of other specs; for the spec's own
    /// seals use `spec_seals`.
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (spec_id, limit=None, format="dict"))]
    fn spec_log(
        &self,
        py: Python,
        spec_id: &str,
        limit: Option<usize>,
        format: &str,
    ) -> PyResult<PyObject> {
        let mut seals = self.inner.spec_log(spec_id).map_err(writ_err)?;
        if let Some(n) = limit {
            seals.truncate(n);
        }
        format_seals(py, &seals, format)
    }

    /// The spec's own seals, newest first, from its `sealed_by` record
    /// (S.4a). Unlike `spec_log`, never includes other specs' ancestor
    /// seals; use it for per-spec counts and file lists.
    #[pyo3(signature = (spec_id, limit=None, format="dict"))]
    fn spec_seals(
        &self,
        py: Python,
        spec_id: &str,
        limit: Option<usize>,
        format: &str,
    ) -> PyResult<PyObject> {
        let mut seals = self.inner.spec_seals(spec_id).map_err(writ_err)?;
        if let Some(n) = limit {
            seals.truncate(n);
        }
        format_seals(py, &seals, format)
    }

    /// Unified log across ALL heads (global + spec branches), deduped, newest-first.
    /// Shows seals from diverged branches that `log()` would miss.
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (limit=None, format="dict"))]
    fn log_all(&self, py: Python, limit: Option<usize>, format: &str) -> PyResult<PyObject> {
        let mut seals = self.inner.log_all().map_err(writ_err)?;
        if let Some(n) = limit {
            seals.truncate(n);
        }
        format_seals(py, &seals, format)
    }

    /// Get diverged branch information for multi-agent convergence.
    fn diverged_branches(&self, py: Python) -> PyResult<PyObject> {
        let diverged = self.inner.diverged_branches().map_err(writ_err)?;
        to_pydict(py, &diverged)
    }

    /// Get the tip seal ID for a specific spec.
    fn spec_head(&self, spec_id: &str) -> PyResult<Option<String>> {
        self.inner.spec_head(spec_id).map_err(writ_err)
    }

    /// Get high-level project status: agent activity, spec progress,
    /// commit readiness. Complements `state()` (low-level plumbing)
    /// with fleet-aware, progress-oriented porcelain.
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (format="dict"))]
    fn status(&self, py: Python, format: &str) -> PyResult<PyObject> {
        let status = self.inner.status().map_err(writ_err)?;
        format_status(py, &status, format)
    }

    /// Diff working tree against HEAD with optional filtering.
    ///
    /// Filtering parameters (all optional):
    /// - `spec`: Filter to files changed by a specific spec ID.
    /// - `agent`: Filter to files changed by a specific agent ID.
    /// - `completed`: Only show changes from completed specs.
    /// - `include_all`: When combined with `completed`, also include in-progress specs.
    /// - `file`: Filter to a single file path.
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (spec=None, agent=None, completed=false, include_all=false, file=None, format="dict"))]
    #[allow(clippy::too_many_arguments)]
    fn diff(
        &self,
        py: Python,
        spec: Option<&str>,
        agent: Option<&str>,
        completed: bool,
        include_all: bool,
        file: Option<&str>,
        format: &str,
    ) -> PyResult<PyObject> {
        let mut diff = self.inner.diff().map_err(writ_err)?;

        let has_filter = spec.is_some() || agent.is_some() || completed || file.is_some();
        if has_filter {
            let allowed = self.collect_filtered_paths(spec, agent, completed, include_all, file)?;
            diff.files.retain(|f| allowed.contains(&f.path));
            diff.files_changed = diff.files.len();
            diff.total_additions = diff.files.iter().map(|f| f.additions).sum();
            diff.total_deletions = diff.files.iter().map(|f| f.deletions).sum();
        }

        format_diff(py, &diff, format)
    }

    /// Diff between two seals (supports short ID prefixes).
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (from_id, to_id, format="dict"))]
    fn diff_seals(
        &self,
        py: Python,
        from_id: &str,
        to_id: &str,
        format: &str,
    ) -> PyResult<PyObject> {
        let diff = self.inner.diff_seals(from_id, to_id).map_err(writ_err)?;
        format_diff(py, &diff, format)
    }

    /// Diff a single seal vs its parent (or vs empty for first seal).
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (seal_id, format="dict"))]
    fn diff_seal(&self, py: Python, seal_id: &str, format: &str) -> PyResult<PyObject> {
        let diff = self.inner.diff_seal(seal_id).map_err(writ_err)?;
        format_diff(py, &diff, format)
    }

    /// Get structured context for LLM consumption.
    ///
    /// Optional filters narrow the seal history before `seal_limit` is applied:
    /// - `status`: "in-progress", "complete", or "blocked"
    /// - `agent`: agent ID string (filters seal history)
    /// - `for_agent`: agent ID string (scopes entire context to agent's world)
    ///
    /// `format` controls the return type:
    /// - `"dict"` (default): returns a parsed Python dict
    /// - `"json"`: returns a pretty-printed JSON string
    /// - `"json-compact"`: returns a minified JSON string
    /// - `"toon"`: returns a TOON string (20-33% fewer bytes than JSON)
    /// - `"brief"`: returns the task-start brief view as a TOON string
    /// - `"brief-dict"`: returns the brief view as a dict
    ///
    /// Size controls:
    /// - `max_files`: cap for every path list (default 50, `0` = unlimited).
    ///   Truncated lists carry `truncated: True` and `omitted: N`.
    /// - `budget`: trim until the output fits this many bytes in `format`
    ///   (compact JSON for `"dict"`).
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (spec=None, seal_limit=10, status=None, agent=None, for_agent=None, format="dict", max_files=None, budget=None))]
    fn context(
        &self,
        py: Python,
        spec: Option<String>,
        seal_limit: usize,
        status: Option<String>,
        agent: Option<String>,
        for_agent: Option<String>,
        format: &str,
        max_files: Option<usize>,
        budget: Option<usize>,
    ) -> PyResult<PyObject> {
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
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "unknown status filter: '{other}' (use in-progress, complete, or blocked)"
                )));
            }
            None => None,
        };
        let filter = ContextFilter {
            status: filter_status,
            agent,
            workspace: None,
        };
        let limits = ContextLimits::from_user(max_files, budget);
        let measure_with = writ_core::format::formatter_for(format);
        let measure = |c: &ContextOutput| -> writ_core::WritResult<usize> {
            match &measure_with {
                Some(f) => Ok(f.format_context(c)?.len()),
                None => Ok(serde_json::to_string(c)?.len()),
            }
        };
        let ctx = self
            .inner
            .context_limited(scope, seal_limit, &filter, &limits, measure)
            .map_err(writ_err)?;

        match format {
            "dict" => to_pydict(py, &ctx),
            "json" | "json-compact" | "toon" => {
                let formatter = writ_core::format::formatter_for(format)
                    .ok_or_else(|| WritError::new_err(format!("unknown format: '{format}'")))?;
                let output = formatter
                    .format_context(&ctx)
                    .map_err(|e| WritError::new_err(e.to_string()))?;
                Ok(pyo3::types::PyString::new(py, &output).into_any().unbind())
            }
            "brief" => {
                let output = writ_core::format::format_brief_context(&ctx, None)
                    .map_err(|e| WritError::new_err(e.to_string()))?;
                Ok(pyo3::types::PyString::new(py, &output).into_any().unbind())
            }
            "brief-dict" => {
                let brief = writ_core::context::BriefContext::from_context(&ctx);
                to_pydict(py, &brief)
            }
            other => Err(WritError::new_err(format!(
                "unknown format: '{other}' (expected 'dict', 'json', 'json-compact', 'toon', 'brief', or 'brief-dict')"
            ))),
        }
    }

    /// Load a seal by full or short ID.
    fn get_seal(&self, py: Python, seal_id: &str) -> PyResult<PyObject> {
        let seal = self.inner.get_seal(seal_id).map_err(writ_err)?;
        to_pydict(py, &seal)
    }

    /// Restore working directory to a specific seal's state.
    ///
    /// With `paths` (finding 244), only those files are written from the
    /// seal; the index, HEAD and every other file are left as they are. A
    /// path the seal does not hold raises and nothing is written.
    #[pyo3(signature = (seal_id, paths=None))]
    fn restore(&self, py: Python, seal_id: &str, paths: Option<Vec<String>>) -> PyResult<PyObject> {
        let result = match paths {
            Some(p) => self.inner.restore_paths(seal_id, &p),
            None => self.inner.restore(seal_id),
        }
        .map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Register a new spec. Returns the created spec as a dict.
    ///
    /// If `id` is omitted (or None), a hash-based ID is auto-generated from the title.
    /// A human-readable `slug` is always derived from the title.
    ///
    /// Supports three calling patterns:
    ///   add_spec(id="my-id", title="My Title")   — explicit ID (keyword)
    ///   add_spec("my-id", "My Title")             — explicit ID (positional, backward compat)
    ///   add_spec(title="OAuth2 auth")             — auto-generated ID
    ///
    /// `file_scope` declares the files the spec owns (paths, `dir/`
    /// prefixes, globs); seals without `paths` then capture exactly these.
    ///
    /// The spec records its creator (`agent_id`, resolved like `seal`) and is
    /// claimed only when `claim=True` (S.3).
    #[pyo3(signature = (id=None, title="", description="", acceptance_criteria=None, design_notes=None, tech_stack=None, file_scope=None, agent_id=None, claim=false))]
    #[allow(clippy::too_many_arguments)]
    fn add_spec(
        &self,
        py: Python,
        id: Option<&str>,
        title: &str,
        description: &str,
        acceptance_criteria: Option<Vec<String>>,
        design_notes: Option<Vec<String>>,
        tech_stack: Option<Vec<String>>,
        file_scope: Option<Vec<String>>,
        agent_id: Option<&str>,
        claim: bool,
    ) -> PyResult<PyObject> {
        let (final_id, final_title) = match (id, title.is_empty()) {
            // add_spec(title="OAuth2 auth") — auto-generate ID from title
            (None, false) => (writ_core::repo::generate_spec_id(title), title.to_string()),
            // add_spec(id="my-id", title="My Title") or positional add_spec("id", "title")
            (Some(id), false) => (id.to_string(), title.to_string()),
            // add_spec(id="my-id") with no title — error, title is required
            (Some(_), true) => {
                return Err(WritError::new_err(
                    "add_spec requires a title — use add_spec(id=\"my-id\", title=\"My Title\") \
                     or add_spec(title=\"My Title\") for auto-generated ID",
                ));
            }
            // add_spec() — nothing provided
            (None, true) => {
                return Err(WritError::new_err("add_spec requires at least a title"));
            }
        };
        let slug = writ_core::repo::slugify_title(&final_title);
        let mut spec = Spec::with_slug(final_id, slug, final_title, description.to_string());
        if let Some(ac) = acceptance_criteria {
            spec.acceptance_criteria = ac;
        }
        if let Some(dn) = design_notes {
            spec.design_notes = dn;
        }
        if let Some(ts) = tech_stack {
            spec.tech_stack = ts;
        }
        if let Some(fs) = file_scope {
            spec.file_scope = writ_core::seal_scope::split_scope_entries(&fs);
        }
        let creator = resolve_py_agent(&self.inner, agent_id, None)?.id;
        spec.created_by = Some(creator.clone());
        self.inner.add_spec(&spec).map_err(writ_err)?;
        if claim {
            self.inner
                .spec_claim(&spec.id, &creator)
                .map_err(writ_err)?;
            spec.claimed_by = Some(creator);
        }
        to_pydict(py, &spec)
    }

    /// Resolve a spec by ID, ID prefix, slug, or slug prefix.
    fn resolve_spec(&self, py: Python, input: &str) -> PyResult<PyObject> {
        let spec = self.inner.resolve_spec(input).map_err(writ_err)?;
        to_pydict(py, &spec)
    }

    /// Load a spec by exact ID.
    fn get_spec(&self, py: Python, id: &str) -> PyResult<PyObject> {
        let spec = self.inner.load_spec(id).map_err(writ_err)?;
        to_pydict(py, &spec)
    }

    /// Update a spec's mutable fields.
    #[pyo3(signature = (id, status=None, depends_on=None, file_scope=None, acceptance_criteria=None, design_notes=None, tech_stack=None))]
    #[allow(clippy::too_many_arguments)]
    fn update_spec(
        &self,
        py: Python,
        id: &str,
        status: Option<&str>,
        depends_on: Option<Vec<String>>,
        file_scope: Option<Vec<String>>,
        acceptance_criteria: Option<Vec<String>>,
        design_notes: Option<Vec<String>>,
        tech_stack: Option<Vec<String>>,
    ) -> PyResult<PyObject> {
        let parsed_status = match status {
            Some(s) => Some(parse_spec_status(s)?),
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

        let spec = self.inner.update_spec(id, update).map_err(writ_err)?;
        to_pydict(py, &spec)
    }

    /// List all specs.
    ///
    /// `format` controls the return type: "dict" (default), "json",
    /// "json-compact", or "toon".
    #[pyo3(signature = (format="dict"))]
    fn list_specs(&self, py: Python, format: &str) -> PyResult<PyObject> {
        let specs = self.inner.list_specs().map_err(writ_err)?;
        format_specs(py, &specs, format)
    }

    /// Analyze convergence between two specs (three-way merge).
    ///
    /// Returns a ConvergenceReport dict with auto_merged, conflicts,
    /// left_only, right_only, and is_clean fields.
    fn converge(&self, py: Python, left_spec: &str, right_spec: &str) -> PyResult<PyObject> {
        let report = self
            .inner
            .converge(left_spec, right_spec)
            .map_err(writ_err)?;
        to_pydict(py, &report)
    }

    /// Apply a convergence result to the working directory.
    ///
    /// Writes merged files and resolved conflicts to disk.
    /// Does NOT create a seal — call `seal()` after to capture the result.
    ///
    /// `report` should be the dict returned by `converge()`.
    /// `resolutions` is a list of dicts with `path` and `content` keys
    /// (only needed if the report has conflicts).
    #[pyo3(signature = (report, resolutions=None))]
    fn apply_convergence(
        &self,
        py: Python,
        report: PyObject,
        resolutions: Option<PyObject>,
    ) -> PyResult<()> {
        let report: writ_core::convergence::ConvergenceReport =
            pythonize::depythonize(report.bind(py))
                .map_err(|e| WritError::new_err(e.to_string()))?;

        let resolutions: Vec<writ_core::convergence::FileResolution> = match resolutions {
            Some(r) => {
                pythonize::depythonize(r.bind(py)).map_err(|e| WritError::new_err(e.to_string()))?
            }
            None => Vec::new(),
        };

        self.inner
            .apply_convergence(&report, &resolutions)
            .map_err(writ_err)?;

        Ok(())
    }

    /// Converge ALL diverged branches in sequence.
    ///
    /// Returns a ConvergeAllReport dict with per-step merge results,
    /// conflict resolutions, and warnings about potential content loss.
    ///
    /// `strategy` controls the fallback for irreconcilable conflicts:
    /// "escalate" (default) records full context for review; "manual" leaves
    /// unresolved; "most-recent" (deprecated) picks the most recently sealed
    /// version; "orchestrator" returns structured data.
    /// Deterministic patterns always run regardless of strategy.
    ///
    /// When `apply` is True, merged files are written to the working directory.
    #[pyo3(signature = (strategy="escalate", apply=false))]
    fn converge_all(&self, py: Python, strategy: &str, apply: bool) -> PyResult<PyObject> {
        let strat = match strategy {
            "escalate" => writ_core::convergence::ConvergeStrategy::Escalate,
            "most-recent" => {
                eprintln!(
                    "writ warning: 'most-recent' strategy is deprecated; use 'escalate' instead"
                );
                #[allow(deprecated)]
                writ_core::convergence::ConvergeStrategy::MostRecent
            }
            "orchestrator" => writ_core::convergence::ConvergeStrategy::Orchestrator,
            "manual" => writ_core::convergence::ConvergeStrategy::Manual,
            _ => writ_core::convergence::ConvergeStrategy::Escalate,
        };
        let report = self.inner.converge_all(strat, apply).map_err(writ_err)?;
        to_pydict(py, &report)
    }

    /// V3 seal-tree convergence for specific specs.
    #[pyo3(signature = (spec_ids, strategy="escalate"))]
    fn converge_from_seal_trees(
        &self,
        py: Python,
        spec_ids: Vec<String>,
        strategy: &str,
    ) -> PyResult<PyObject> {
        let strat = match strategy {
            "escalate" => writ_core::convergence::ConvergeStrategy::Escalate,
            "orchestrator" => writ_core::convergence::ConvergeStrategy::Orchestrator,
            "manual" => writ_core::convergence::ConvergeStrategy::Manual,
            "most-recent" =>
            {
                #[allow(deprecated)]
                writ_core::convergence::ConvergeStrategy::MostRecent
            }
            _ => writ_core::convergence::ConvergeStrategy::Escalate,
        };
        let report = self
            .inner
            .converge_from_seal_trees(&spec_ids, strat)
            .map_err(writ_err)?;
        to_pydict(py, &report)
    }

    /// Finalize pending shadow convergence into a seal.
    fn finalize_convergence(&self, py: Python) -> PyResult<PyObject> {
        let report = self.inner.finalize_convergence().map_err(writ_err)?;
        to_pydict(py, &report)
    }

    /// Materialize convergence shadow results to disk.
    fn materialize_convergence(&self, report: PyObject, py: Python) -> PyResult<()> {
        let report_val: writ_core::repo::SealTreeConvergenceReport =
            pythonize::depythonize(report.bind(py)).map_err(|e| {
                pyo3::exceptions::PyValueError::new_err(format!(
                    "failed to deserialize convergence report: {e}"
                ))
            })?;
        self.inner
            .materialize_convergence(&report_val)
            .map_err(writ_err)?;
        Ok(())
    }

    /// Archive orphaned specs (Pending, no seals, no agent).
    ///
    /// Returns a list of spec IDs that were archived (cancelled for GC).
    fn archive_orphaned_specs(&self, py: Python) -> PyResult<PyObject> {
        let archived = self.inner.archive_orphaned_specs().map_err(writ_err)?;
        to_pydict(py, &archived)
    }

    /// Return specs eligible for convergence right now.
    ///
    /// Useful for debugging convergence pool issues — shows which specs
    /// would participate if convergence ran. Includes any spec that has
    /// seals, is uncommitted, and is post-epoch.
    #[pyo3(signature = (format="dict"))]
    fn convergence_eligible_specs(&self, py: Python, format: &str) -> PyResult<PyObject> {
        let specs = self.inner.convergence_eligible_specs().map_err(writ_err)?;
        format_specs(py, &specs, format)
    }

    /// Import git state as a writ baseline seal.
    #[pyo3(signature = (git_ref="HEAD", agent_id="bridge", agent_type="agent"))]
    fn bridge_import(
        &self,
        py: Python,
        git_ref: &str,
        agent_id: &str,
        agent_type: &str,
    ) -> PyResult<PyObject> {
        let agent = AgentIdentity {
            id: agent_id.to_string(),
            agent_type: parse_agent_type(agent_type)?,
        };
        let result = self
            .inner
            .bridge_import(Some(git_ref), agent)
            .map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Export writ seals as git commits on a branch.
    #[pyo3(signature = (branch="writ/export"))]
    fn bridge_export(&self, py: Python, branch: &str) -> PyResult<PyObject> {
        let result = self.inner.bridge_export(Some(branch)).map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Get bridge sync status.
    fn bridge_status(&self, py: Python) -> PyResult<PyObject> {
        let status = self.inner.bridge_status().map_err(writ_err)?;
        to_pydict(py, &status)
    }

    /// Human-readable summary of all work done in this writ session.
    fn summary(&self, py: Python) -> PyResult<PyObject> {
        let summary = self.inner.summary().map_err(writ_err)?;
        to_pydict(py, &summary)
    }

    /// Initialize a bare remote directory.
    #[staticmethod]
    fn remote_init(path: &str) -> PyResult<()> {
        let p = PathBuf::from(path);
        writ_core::Repository::remote_init(&p).map_err(writ_err)?;
        Ok(())
    }

    /// Add a named remote to this repository's config.
    fn remote_add(&self, name: &str, path: &str) -> PyResult<()> {
        self.inner.remote_add(name, path).map_err(writ_err)?;
        Ok(())
    }

    /// Remove a named remote.
    fn remote_remove(&self, name: &str) -> PyResult<()> {
        self.inner.remote_remove(name).map_err(writ_err)?;
        Ok(())
    }

    /// List all configured remotes as a dict.
    fn remote_list(&self, py: Python) -> PyResult<PyObject> {
        let remotes = self.inner.remote_list().map_err(writ_err)?;
        to_pydict(py, &remotes)
    }

    /// Push local state to a named remote.
    #[pyo3(signature = (remote="origin"))]
    fn push(&self, py: Python, remote: &str) -> PyResult<PyObject> {
        let result = self.inner.push(remote).map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Pull remote state into local.
    #[pyo3(signature = (remote="origin"))]
    fn pull(&self, py: Python, remote: &str) -> PyResult<PyObject> {
        let result = self.inner.pull(remote).map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Get sync status with a remote.
    #[pyo3(signature = (remote="origin"))]
    fn remote_status(&self, py: Python, remote: &str) -> PyResult<PyObject> {
        let status = self.inner.remote_status(remote).map_err(writ_err)?;
        to_pydict(py, &status)
    }

    /// Verify the cryptographic integrity of the seal chain from HEAD.
    ///
    /// Returns a dict with: total_seals, verified, unsecured, signed,
    /// unsigned, failures, valid. With no key, each signature is checked
    /// against its own agent's key in the store (finding 199).
    /// If `use_convergence_key` is True, every signature is checked against
    /// the convergence engine's key instead.
    #[pyo3(signature = (use_convergence_key=false))]
    fn verify_chain(&self, py: Python, use_convergence_key: bool) -> PyResult<PyObject> {
        let vk = if use_convergence_key {
            self.inner.convergence_verifying_key()
        } else {
            None
        };
        let result = self.inner.verify_chain(vk.as_ref()).map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Verify a single seal's cryptographic integrity.
    ///
    /// Returns a dict with: seal_id, content_hash_valid, chain_hash_valid,
    /// signature_present, signature_valid, error.
    #[pyo3(signature = (seal_id, use_convergence_key=false))]
    fn verify_seal(
        &self,
        py: Python,
        seal_id: &str,
        use_convergence_key: bool,
    ) -> PyResult<PyObject> {
        let seal = self.inner.get_seal(seal_id).map_err(writ_err)?;
        // Finding 199: without the convergence flag, the seal's own
        // agent's key, so a signature is checked, not skipped.
        let vk = if use_convergence_key {
            self.inner.convergence_verifying_key()
        } else {
            self.inner.agent_verifying_key(&seal.agent.id)
        };
        let result = self.inner.verify_seal(&seal, vk.as_ref());
        to_pydict(py, &result)
    }

    // -------------------------------------------------------------------
    // GC & lifecycle
    // -------------------------------------------------------------------

    /// Get a storage report for this repository.
    ///
    /// Returns a dict with: total_bytes, seal_bytes, working_state_bytes,
    /// security_event_bytes, key_bytes, agent_bytes, gc_bytes, other_bytes,
    /// budget_bytes.
    fn storage_report(&self, py: Python) -> PyResult<PyObject> {
        let report = self.inner.storage_report().map_err(writ_err)?;
        to_pydict(py, &report)
    }

    /// Get GC status: storage report, spec lifecycle counts, stale warnings.
    ///
    /// Returns a dict with storage breakdown, per-state spec counts, and
    /// stale spec candidates.
    fn gc_status(&self, py: Python) -> PyResult<PyObject> {
        let writ_dir = self.inner.writ_dir();
        let config = writ_core::gc::GcConfig::load(writ_dir).map_err(writ_err)?;
        let specs = self.inner.list_specs().map_err(writ_err)?;
        let storage =
            writ_core::gc::StorageReport::scan(writ_dir, config.budget_bytes).map_err(writ_err)?;
        let stale = self.inner.scan_stale_specs(&config).map_err(writ_err)?;

        let mut active = 0usize;
        let mut stale_count = 0usize;
        let mut completed = 0usize;
        let mut cancelled = 0usize;
        let mut archived = 0usize;

        for spec in &specs {
            match spec.lifecycle_state {
                writ_core::spec::LifecycleState::Active => active += 1,
                writ_core::spec::LifecycleState::Stale => stale_count += 1,
                writ_core::spec::LifecycleState::Completed => completed += 1,
                writ_core::spec::LifecycleState::Cancelled => cancelled += 1,
                writ_core::spec::LifecycleState::Archived => archived += 1,
            }
        }

        // Orphan analysis
        let all_seals = writ_core::gc::load_all_seals(writ_dir).map_err(writ_err)?;
        let orphans =
            writ_core::gc::find_orphaned_objects(writ_dir, &all_seals).map_err(writ_err)?;
        let orphan_bytes: u64 = orphans.iter().map(|o| o.size_bytes).sum();

        let result = serde_json::json!({
            "storage": storage,
            "usage_pct": storage.usage_pct(),
            "specs": {
                "total": specs.len(),
                "active": active,
                "stale": stale_count,
                "completed": completed,
                "cancelled": cancelled,
                "archived": archived,
            },
            "stale_candidates": stale.iter().map(|(id, secs)| {
                serde_json::json!({"spec_id": id, "inactive_seconds": secs})
            }).collect::<Vec<_>>(),
            "orphaned_objects": orphans.len(),
            "orphaned_bytes": orphan_bytes,
            "mode": config.mode,
            "budget_bytes": config.budget_bytes,
        });
        to_pydict(py, &result)
    }

    /// Generate a GC plan without executing it (dry run).
    ///
    /// Returns a dict with: generated_at, storage, actions, summary.
    fn gc_dry_run(&self, py: Python) -> PyResult<PyObject> {
        let writ_dir = self.inner.writ_dir();
        let config = writ_core::gc::GcConfig::load(writ_dir).map_err(writ_err)?;
        let specs = self.inner.list_specs().map_err(writ_err)?;
        let logger = writ_core::security::SecurityEventLogger::new(writ_dir);
        let events = logger.read_events(None).map_err(writ_err)?;
        let plan = writ_core::gc::GcPlan::generate(writ_dir, &config, &specs, &events)
            .map_err(writ_err)?;
        to_pydict(py, &plan)
    }

    /// Run garbage collection (generate plan and execute).
    ///
    /// Returns a dict with: audit record, specs_cleaned, events_cleaned,
    /// transitions_applied.
    fn gc(&self, py: Python) -> PyResult<PyObject> {
        let writ_dir = self.inner.writ_dir();
        let config = writ_core::gc::GcConfig::load(writ_dir).map_err(writ_err)?;
        let specs = self.inner.list_specs().map_err(writ_err)?;
        let logger = writ_core::security::SecurityEventLogger::new(writ_dir);
        let events = logger.read_events(None).map_err(writ_err)?;
        let plan = writ_core::gc::GcPlan::generate(writ_dir, &config, &specs, &events)
            .map_err(writ_err)?;
        let result = writ_core::gc::execute_plan(writ_dir, &plan, &specs).map_err(writ_err)?;

        // If events were marked for cleaning, actually clean the events file.
        if result.events_cleaned > 0 {
            logger
                .clean_events(&config.security_events)
                .map_err(writ_err)?;
        }

        let output = serde_json::json!({
            "audit": result.audit,
            "specs_cleaned": result.specs_cleaned,
            "events_cleaned": result.events_cleaned,
            "transitions_applied": result.transitions_applied.iter().map(|(id, from, to)| {
                serde_json::json!({"spec_id": id, "from": from, "to": to})
            }).collect::<Vec<_>>(),
            "objects_pruned": result.objects_pruned,
            "bytes_freed": result.bytes_freed,
            "objects_recompressed": result.objects_recompressed,
            "recompression_savings": result.recompression_savings,
        });
        to_pydict(py, &output)
    }

    /// Prune objects from committed specs (work already in git).
    ///
    /// Parameters:
    /// - `keep_days`: Grace period — committed objects younger than this are kept (default: 7).
    /// - `dry_run`: If True, returns the plan without executing (default: False).
    ///
    /// Returns a dict. For dry_run: plan with actions/summary. For execution:
    /// objects_pruned, bytes_freed, seals_archived.
    #[pyo3(signature = (keep_days=7, dry_run=false))]
    fn gc_committed(&self, py: Python, keep_days: u64, dry_run: bool) -> PyResult<PyObject> {
        let writ_dir = self.inner.writ_dir();
        let specs = self.inner.list_specs().map_err(writ_err)?;
        let plan = writ_core::gc::GcPlan::generate_committed(writ_dir, &specs, keep_days)
            .map_err(writ_err)?;

        if dry_run {
            return to_pydict(py, &plan);
        }

        let result = writ_core::gc::execute_plan(writ_dir, &plan, &specs).map_err(writ_err)?;

        let output = serde_json::json!({
            "objects_pruned": result.objects_pruned,
            "bytes_freed": result.bytes_freed,
            "seals_archived": result.seals_archived,
            "specs_cleaned": result.specs_cleaned,
        });
        to_pydict(py, &output)
    }

    /// Audit the object store: breakdown of active vs committed data.
    ///
    /// Returns a dict with total bytes, seal/spec counts, orphan info,
    /// and committed-prunable object/seal counts.
    fn gc_audit(&self, py: Python) -> PyResult<PyObject> {
        use writ_core::gc::{
            find_committed_prunable, find_orphaned_objects, load_all_seals, StorageReport,
        };
        use writ_core::spec::CommitState;

        let writ_dir = self.inner.writ_dir();
        let specs = self.inner.list_specs().map_err(writ_err)?;
        let all_seals = load_all_seals(writ_dir).map_err(writ_err)?;
        let report = StorageReport::scan(writ_dir, 0).map_err(writ_err)?;

        let active_specs = specs
            .iter()
            .filter(|s| matches!(s.commit_state, CommitState::Uncommitted))
            .count();
        let committed_specs = specs.len() - active_specs;

        let committed_spec_ids: std::collections::HashSet<String> = specs
            .iter()
            .filter(|s| matches!(s.commit_state, CommitState::Committed | CommitState::Pushed))
            .map(|s| s.id.clone())
            .collect();
        let active_seals = all_seals
            .iter()
            .filter(|s| {
                s.spec_id
                    .as_ref()
                    .map(|id| !committed_spec_ids.contains(id))
                    .unwrap_or(true)
            })
            .count();
        let committed_seals = all_seals.len() - active_seals;

        let orphans = find_orphaned_objects(writ_dir, &all_seals).map_err(writ_err)?;
        let orphan_bytes: u64 = orphans.iter().map(|o| o.size_bytes).sum();
        let committed_prunable =
            find_committed_prunable(writ_dir, &specs, &all_seals, 0).map_err(writ_err)?;

        let output = serde_json::json!({
            "total_other_bytes": report.other_bytes,
            "total_seal_bytes": report.seal_bytes,
            "total_seals": all_seals.len(),
            "active_seals": active_seals,
            "committed_seals": committed_seals,
            "active_specs": active_specs,
            "committed_specs": committed_specs,
            "orphaned_objects": orphans.len(),
            "orphaned_bytes": orphan_bytes,
            "committed_prunable_objects": committed_prunable.object_hashes.len(),
            "committed_prunable_bytes": committed_prunable.total_bytes,
            "committed_prunable_seals": committed_prunable.seal_ids.len(),
        });
        to_pydict(py, &output)
    }

    /// Cancel a spec (transition lifecycle to Cancelled).
    ///
    /// Allowed from Active or Stale states.
    fn cancel_spec(&self, spec_id: &str) -> PyResult<()> {
        self.inner.cancel_spec(spec_id).map_err(writ_err)?;
        Ok(())
    }

    /// Complete a spec's lifecycle (transition to Completed).
    ///
    /// Requires the spec's user-facing status to already be 'complete'.
    fn complete_spec(&self, spec_id: &str) -> PyResult<()> {
        self.inner.complete_spec(spec_id).map_err(writ_err)?;
        Ok(())
    }

    /// Regenerate referenced-but-missing store objects (`writ repair`).
    ///
    /// Searches the working tree, then git history, for each missing
    /// object's content and writes only SHA-256-verified matches. With
    /// `dry_run=True` nothing is written; the report says what a real run
    /// would recover.
    ///
    /// Returns a dict: `dry_run`, `missing`, `recovered` (hash, path,
    /// source), `unrecoverable` (hash, path, searched_paths, reason),
    /// `unreadable_trees`, and `is_clean` (nothing left missing).
    #[pyo3(signature = (dry_run=false))]
    fn repair(&self, py: Python, dry_run: bool) -> PyResult<PyObject> {
        #[derive(serde::Serialize)]
        struct RepairResult {
            #[serde(flatten)]
            report: writ_core::repair::RepairReport,
            is_clean: bool,
        }
        let report =
            writ_core::repair::repair_store(self.inner.root(), self.inner.writ_dir(), dry_run)
                .map_err(writ_err)?;
        let is_clean = report.is_clean();
        to_pydict(py, &RepairResult { report, is_clean })
    }

    /// Commit completed spec work to git (programmatic `writ finish`).
    ///
    /// Parameters:
    /// - `strategy`: "single" (default) or "per-spec"
    /// - `message`: Optional commit message override. If None, auto-generates from spec summaries.
    /// - `dry_run`: If True, returns what would be committed without actually committing.
    /// - `specs`: Optional list of spec IDs to finish. If None, finishes all committable specs.
    ///
    /// Returns a dict with `commits` (list of {hash, message, specs}), `strategy`, `dry_run`.
    #[pyo3(signature = (strategy="single", message=None, dry_run=false, specs=None))]
    fn finish(
        &self,
        py: Python,
        strategy: &str,
        message: Option<String>,
        dry_run: bool,
        specs: Option<Vec<String>>,
    ) -> PyResult<PyObject> {
        use serde::Serialize;
        use writ_core::git_ops::{Git2Ops, GitOps};

        #[derive(Serialize)]
        struct FinishCommit {
            hash: String,
            message: String,
            specs: Vec<String>,
        }

        #[derive(Serialize)]
        struct FinishResult {
            commits: Vec<FinishCommit>,
            strategy: String,
            dry_run: bool,
            specs_finished: usize,
            /// What was left out (S.1): drift, unsealed, in-progress paths.
            #[serde(skip_serializing_if = "Option::is_none")]
            left_out: Option<writ_core::repo::FinishPlan>,
            /// Sealed paths git refused to stage, with reasons (finding 44).
            #[serde(skip_serializing_if = "Vec::is_empty")]
            refused: Vec<(String, String)>,
        }

        // Validate strategy
        if strategy != "single" && strategy != "per-spec" {
            return Err(WritError::new_err(format!(
                "unknown strategy: '{}' (expected 'single' or 'per-spec')",
                strategy
            )));
        }

        let all_specs = self.inner.list_specs().map_err(writ_err)?;
        let committable: Vec<_> = all_specs
            .iter()
            .filter(|s| {
                if !s.is_committable() {
                    return false;
                }
                match &specs {
                    Some(ids) => ids.iter().any(|id| id == &s.id),
                    None => true,
                }
            })
            .collect();

        if committable.is_empty() {
            let result = FinishResult {
                commits: Vec::new(),
                strategy: strategy.to_string(),
                dry_run,
                specs_finished: 0,
                left_out: None,
                refused: Vec::new(),
            };
            return to_pydict(py, &result);
        }

        if dry_run {
            // Return what would be committed without doing it
            let spec_ids: Vec<String> = committable.iter().map(|s| s.id.clone()).collect();
            let msg = message.unwrap_or_else(|| {
                committable
                    .iter()
                    .map(|s| s.completion_summary.as_deref().unwrap_or(&s.title))
                    .collect::<Vec<_>>()
                    .join("; ")
            });
            let order = self.inner.finish_order(&spec_ids).map_err(writ_err)?;
            let commits = match strategy {
                "per-spec" => order
                    .iter()
                    .filter_map(|id| committable.iter().find(|s| &s.id == id))
                    .map(|s| FinishCommit {
                        hash: "(dry-run)".to_string(),
                        message: format!(
                            "{}: {}",
                            s.id,
                            s.completion_summary.as_deref().unwrap_or(&s.title)
                        ),
                        specs: vec![s.id.clone()],
                    })
                    .collect(),
                _ => vec![FinishCommit {
                    hash: "(dry-run)".to_string(),
                    message: msg,
                    specs: spec_ids,
                }],
            };
            let ids: Vec<String> = committable.iter().map(|s| s.id.clone()).collect();
            let result = FinishResult {
                specs_finished: committable.len(),
                commits,
                strategy: strategy.to_string(),
                dry_run: true,
                left_out: Some(self.inner.finish_plan(&ids).map_err(writ_err)?),
                refused: Vec::new(),
            };
            return to_pydict(py, &result);
        }

        // Open git repo
        let root = self.inner.root();
        let git = Git2Ops::open(root).map_err(|e| WritError::new_err(e.to_string()))?;

        let mut commits = Vec::new();
        let mut refused: Vec<(String, String)> = Vec::new();
        let all_ids: Vec<String> = committable.iter().map(|s| s.id.clone()).collect();
        let left_out = self.inner.finish_plan(&all_ids).map_err(writ_err)?;

        match strategy {
            "per-spec" => {
                // S.2: dependency order; a path goes with the first spec's
                // commit and later specs that sealed it still land (marked
                // with the commit that carried it, else HEAD).
                let order = self.inner.finish_order(&all_ids).map_err(writ_err)?;
                let mut carried: std::collections::BTreeMap<String, String> =
                    std::collections::BTreeMap::new();
                let py_err = |e: writ_core::WritError| WritError::new_err(e.to_string());
                for id in &order {
                    let Some(s) = committable.iter().find(|s| &s.id == id) else {
                        continue;
                    };
                    let mut plan = self
                        .inner
                        .finish_plan(std::slice::from_ref(&s.id))
                        .map_err(writ_err)?;
                    let earlier: Option<String> = plan
                        .stage
                        .iter()
                        .filter_map(|(p, _)| carried.get(p).cloned())
                        .next_back();
                    plan.stage.retain(|(p, _)| !carried.contains_key(p));
                    let outcome = self
                        .inner
                        .stage_finish_plan(&git, &plan, false)
                        .map_err(writ_err)?;
                    refused.extend(outcome.refused);

                    if !git.has_staged_changes().map_err(py_err)? {
                        if let Some(hash) = earlier.or(git.head_hash().map_err(py_err)?) {
                            self.inner
                                .mark_spec_committed(&s.id, &hash)
                                .map_err(writ_err)?;
                        }
                        continue;
                    }

                    let msg = format!(
                        "{}: {}",
                        s.id,
                        s.completion_summary.as_deref().unwrap_or(&s.title)
                    );
                    let hash = git.commit(&msg).map_err(py_err)?;
                    for (path, _) in &plan.stage {
                        carried.insert(path.clone(), hash.clone());
                    }
                    self.inner
                        .mark_spec_committed(&s.id, &hash)
                        .map_err(writ_err)?;
                    commits.push(FinishCommit {
                        hash,
                        message: msg,
                        specs: vec![s.id.clone()],
                    });
                }
            }
            _ => {
                // Single commit strategy: completed specs' sealed paths only.
                let outcome = self
                    .inner
                    .stage_finish_plan(&git, &left_out, false)
                    .map_err(writ_err)?;
                refused.extend(outcome.refused);

                if !git
                    .has_staged_changes()
                    .map_err(|e| WritError::new_err(e.to_string()))?
                {
                    let result = FinishResult {
                        commits: Vec::new(),
                        strategy: strategy.to_string(),
                        dry_run: false,
                        specs_finished: 0,
                        left_out: Some(left_out),
                        refused,
                    };
                    return to_pydict(py, &result);
                }

                let spec_ids: Vec<String> = committable.iter().map(|s| s.id.clone()).collect();
                let msg = message.unwrap_or_else(|| {
                    let summary = self.inner.summary().ok();
                    summary
                        .map(|s| s.headline)
                        .unwrap_or_else(|| "writ: commit completed specs".to_string())
                });

                let hash = git
                    .commit(&msg)
                    .map_err(|e| WritError::new_err(e.to_string()))?;
                for s in &committable {
                    let _ = self.inner.mark_spec_committed(&s.id, &hash);
                }
                commits.push(FinishCommit {
                    hash,
                    message: msg,
                    specs: spec_ids,
                });
            }
        }

        let specs_finished = commits.iter().map(|c| c.specs.len()).sum();
        let result = FinishResult {
            commits,
            strategy: strategy.to_string(),
            dry_run: false,
            specs_finished,
            left_out: Some(left_out),
            refused,
        };
        to_pydict(py, &result)
    }

    /// Resolve the spec for an agent when spec_id is omitted.
    ///
    /// If spec_id is provided, resolves it normally (by ID, slug, or prefix).
    /// Otherwise, finds the agent's single claimed in-progress spec.
    /// Returns the spec ID string.
    ///
    /// Raises an error if the agent has 0 or 2+ claimed in-progress specs
    /// and no explicit spec was given.
    #[pyo3(signature = (agent_id, spec_id=None))]
    fn resolve_spec_for_agent(&self, agent_id: &str, spec_id: Option<&str>) -> PyResult<String> {
        self.inner
            .resolve_spec_for_agent(spec_id, agent_id)
            .map_err(writ_err)
    }

    /// Mark a spec as done, making the same final seal as `writ spec done`.
    ///
    /// The final seal takes `paths` when given, otherwise only files the
    /// spec owns; another agent's pending files are never swept. When
    /// nothing is pending the spec closes without a seal. `no_seal=True`
    /// skips the final seal.
    ///
    /// If spec_id is omitted, auto-scopes to the agent's single claimed
    /// in-progress spec. Returns the updated spec as a dict with two extra
    /// keys: `final_seal` (the seal result dict, or None) and `hints`
    /// (left-out files and the paste-ready command that seals them).
    #[pyo3(signature = (spec_id=None, summary=None, agent_id=None, paths=None, no_seal=false))]
    fn spec_done(
        &self,
        py: Python,
        spec_id: Option<&str>,
        summary: Option<String>,
        agent_id: Option<&str>,
        paths: Option<Vec<String>>,
        no_seal: bool,
    ) -> PyResult<PyObject> {
        let agent = resolve_py_agent(&self.inner, agent_id, None)?;
        let resolved_id = match spec_id {
            Some(id) => self.inner.resolve_spec(id).map_err(writ_err)?.id,
            None => {
                if agent.id == "human" {
                    return Err(WritError::new_err(
                        "spec_id required for human agents — pass the spec ID or use agent_id for auto-scoping",
                    ));
                }
                self.inner
                    .resolve_spec_for_agent(None, &agent.id)
                    .map_err(writ_err)?
            }
        };
        // Finding 68: the title stands in for a missing summary.
        let seal_summary = summary
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                self.inner
                    .resolve_spec(&resolved_id)
                    .map(|s| s.title)
                    .unwrap_or_default()
            });
        let agent_name = agent.id.clone();
        let outcome = self
            .inner
            .spec_done(agent, summary, &resolved_id, paths.as_deref(), no_seal)
            .map_err(writ_err)?;
        let mut hints: Vec<String> = outcome.claim_warning.iter().cloned().collect();
        let final_seal = match outcome.final_seal {
            writ_core::repo::FinalSeal::Sealed { seal, scope } => {
                let result = build_seal_result(&self.inner, seal, None, scope, true);
                hints.extend(result.hints.iter().cloned());
                Some(result)
            }
            writ_core::repo::FinalSeal::NothingPending | writ_core::repo::FinalSeal::Skipped => {
                None
            }
            writ_core::repo::FinalSeal::NothingInScope { scope } => {
                hints.push(format!(
                    "NOT_SEALED: every pending file is outside spec '{resolved_id}'; closed without a final seal"
                ));
                hints.extend(scope.hint_lines(&seal_summary, &resolved_id, &agent_name, true));
                None
            }
        };
        let spec = outcome.spec;
        to_pydict(
            py,
            &SpecDoneResult {
                spec,
                final_seal,
                hints,
            },
        )
    }

    /// Reopen a completed spec, returning it to active/in-progress state.
    ///
    /// Only uncommitted completed specs can be reopened. The seal chain is
    /// preserved — a new or existing agent can pick up the spec and continue.
    fn reopen_spec(&self, spec_id: &str) -> PyResult<()> {
        self.inner.reopen_spec(spec_id).map_err(writ_err)?;
        Ok(())
    }

    /// Claim a spec for an agent, preventing duplicate work.
    ///
    /// Parameters:
    /// - `spec_id`: ID of the spec to claim.
    /// - `agent_id`: Agent ID claiming the spec.
    ///
    /// Raises WritError if the spec is already claimed by a different agent.
    /// Idempotent if the same agent re-claims.
    fn spec_claim(&self, spec_id: &str, agent_id: &str) -> PyResult<()> {
        self.inner.spec_claim(spec_id, agent_id).map_err(writ_err)?;
        Ok(())
    }

    /// Release a spec's claim (S.3). The holder may release. Anyone else
    /// needs `stale=True` (released only with proof the holder is gone,
    /// else WritError naming the missing evidence; finding 91) or
    /// `force=True` (a human's decision, recorded as forced).
    ///
    /// Returns the previous holder, or None when the spec was unclaimed.
    #[pyo3(signature = (spec_id, agent_id=None, force=false, stale=false))]
    fn spec_release(
        &self,
        spec_id: &str,
        agent_id: Option<&str>,
        force: bool,
        stale: bool,
    ) -> PyResult<Option<String>> {
        if stale && force {
            return Err(WritError::new_err(
                "spec_release: stale and force are exclusive; stale never acts as force",
            ));
        }
        let agent = resolve_py_agent(&self.inner, agent_id, None)?;
        let released = if stale {
            self.inner.spec_release_stale(spec_id, &agent.id)
        } else {
            self.inner.spec_release(spec_id, &agent.id, force)
        };
        released.map_err(writ_err)
    }

    // -- Propose mode (W.31) --

    /// Create a commit proposal for review (propose mode).
    ///
    /// Parameters:
    /// - `spec_ids`: List of spec IDs to include in the proposal.
    /// - `message`: Proposed commit message.
    /// - `proposed_by`: Who created this proposal (agent ID or orchestrator name).
    /// - `strategy`: Commit strategy ("single" or "per-spec").
    ///
    /// Any pending proposals with overlapping specs are automatically superseded.
    /// Returns the proposal as a dict.
    #[pyo3(signature = (spec_ids, message, proposed_by="cli", strategy="single"))]
    fn propose(
        &self,
        py: Python,
        spec_ids: Vec<String>,
        message: String,
        proposed_by: &str,
        strategy: &str,
    ) -> PyResult<PyObject> {
        let proposal = self
            .inner
            .create_proposal(
                spec_ids,
                message,
                proposed_by.to_string(),
                strategy.to_string(),
            )
            .map_err(writ_err)?;
        to_pydict(py, &proposal)
    }

    /// List all proposals, sorted by creation time (newest first).
    /// Returns a list of proposal dicts.
    fn list_proposals(&self, py: Python) -> PyResult<PyObject> {
        let proposals = self.inner.list_proposals().map_err(writ_err)?;
        to_pydict(py, &proposals)
    }

    /// Accept a pending proposal: marks it accepted.
    /// The actual git commit should be done via `finish()` or externally.
    /// Returns the updated proposal as a dict.
    fn accept_proposal(&self, py: Python, proposal_id: &str) -> PyResult<PyObject> {
        let proposal = self.inner.accept_proposal(proposal_id).map_err(writ_err)?;
        to_pydict(py, &proposal)
    }

    /// Reject a pending proposal. Specs remain completed for future proposals.
    /// Returns the updated proposal as a dict.
    fn reject_proposal(&self, py: Python, proposal_id: &str) -> PyResult<PyObject> {
        let proposal = self.inner.reject_proposal(proposal_id).map_err(writ_err)?;
        to_pydict(py, &proposal)
    }

    // -----------------------------------------------------------------------
    // Upgrade & migration bindings (UPG.12)
    // -----------------------------------------------------------------------

    /// Run the `writ doctor` fast tier. Returns the report as a dict:
    ///   headline: str (names the tier and the survival state; first line)
    ///   tier: "fast"
    ///   survival_last_green: None until the survival tier exists (0.4.1)
    ///   checks_run: list[str]
    ///   findings: list of {check, severity ("red"|"yellow"), message,
    ///             fix_command, needs_human, anyone_may_fix, paths};
    ///             anyone_may_fix is true when any agent may run the fix
    ///             (finding 114)
    ///   clean: bool, red: int, yellow: int, elapsed_ms: int
    fn doctor(&self, py: Python) -> PyResult<PyObject> {
        let report = writ_core::doctor::run(&self.inner).map_err(writ_err)?;
        to_pydict(py, &report)
    }

    /// `writ handoff` (U.3): what happened since `since` (a seal id, a time
    /// in RFC 3339 or YYYY-MM-DD, or "last-finish"; default the last
    /// finish). Returns a dict: window, agents, specs [{id, title, seals,
    /// state, agents, continues?}], merges [{path, specs, resolution,
    /// detail, commit?}], stale_rewrites, unsealed [{path, agent}], doctor
    /// {headline, tier, red, yellow, findings}, next_action (doctor's).
    /// Read only.
    #[pyo3(signature = (since=None, survival=false))]
    fn handoff(&self, py: Python, since: Option<&str>, survival: bool) -> PyResult<PyObject> {
        let h = writ_core::handoff::handoff(
            &self.inner,
            since.map(writ_core::handoff::Since::parse),
            survival,
        )
        .map_err(writ_err)?;
        to_pydict(py, &h)
    }

    /// `writ handoff` as markdown (the CLI default) or "brief".
    #[pyo3(signature = (since=None, format="markdown", survival=false))]
    fn handoff_text(&self, since: Option<&str>, format: &str, survival: bool) -> PyResult<String> {
        let h = writ_core::handoff::handoff(
            &self.inner,
            since.map(writ_core::handoff::Since::parse),
            survival,
        )
        .map_err(writ_err)?;
        match format {
            "markdown" => Ok(writ_core::handoff::to_markdown(&h)),
            "brief" => Ok(writ_core::handoff::to_brief(&h)),
            other => Err(pyo3::exceptions::PyValueError::new_err(format!(
                "unknown format '{other}': use markdown or brief"
            ))),
        }
    }

    /// `writ why <path>` (U.3): {path, history [{seal, spec, agent,
    /// timestamp, change, added, removed, override, continues?}], merge
    /// {commit, specs, resolution, detail} or None}. Read only.
    fn why(&self, py: Python, path: &str) -> PyResult<PyObject> {
        let w = writ_core::why::why(&self.inner, path).map_err(writ_err)?;
        to_pydict(py, &w)
    }

    /// Return version metadata for this repository. Returns a dict with:
    ///   schema_version: int
    ///   created_by: str
    ///   last_opened_by: str
    ///   created_at: str or None
    ///   last_opened_at: str or None
    fn version_info(&self, py: Python) -> PyResult<PyObject> {
        let writ_dir = self.inner.writ_dir();
        let version = writ_core::migrate::RepoVersion::load(writ_dir).map_err(writ_err)?;
        match version {
            Some(v) => to_pydict(py, &v),
            None => {
                // Legacy repo — return minimal info
                let dict = pyo3::types::PyDict::new(py);
                dict.set_item("schema_version", 0)?;
                dict.set_item("created_by", pyo3::types::PyNone::get(py))?;
                dict.set_item("last_opened_by", pyo3::types::PyNone::get(py))?;
                dict.set_item("created_at", pyo3::types::PyNone::get(py))?;
                dict.set_item("last_opened_at", pyo3::types::PyNone::get(py))?;
                Ok(dict.to_object(py))
            }
        }
    }

    // -------------------------------------------------------------------
    // Task management
    // -------------------------------------------------------------------

    /// Create a task (spec + workspace) in one shot.
    ///
    /// This is the Python binding for `writ task "<title>"`. It creates a spec,
    /// a workspace directory at `workspaces/<id>/`, assigns the spec to the
    /// workspace, and ensures `workspaces/` is in `.gitignore`.
    ///
    /// Parameters:
    /// - `title`: Task description (used as spec title and prompt suggestion).
    /// - `id`: Optional override for the auto-derived spec/workspace ID.
    ///
    /// Returns a dict with spec_id, title, workspace_path, workspace_name,
    /// suggested_prompt.
    #[pyo3(signature = (title, id=None))]
    fn create_task(&self, py: Python, title: &str, id: Option<String>) -> PyResult<PyObject> {
        let result = self
            .inner
            .create_task(title.to_string(), id)
            .map_err(writ_err)?;
        to_pydict(py, &result)
    }

    /// Create multiple specs from a list of task descriptions.
    ///
    /// Each task string becomes a spec with an auto-derived ID (slugified title).
    ///
    /// Parameters:
    /// - `tasks`: List of task description strings.
    ///
    /// Returns a list of dicts, each with `spec_id` and `title`.
    fn plan(&self, py: Python, tasks: Vec<String>) -> PyResult<PyObject> {
        let results = self.inner.plan(tasks).map_err(writ_err)?;
        to_pydict(py, &results)
    }

    // -------------------------------------------------------------------
    // Workspace management
    // -------------------------------------------------------------------

    /// Get the active workspace name.
    fn active_workspace(&self) -> String {
        self.inner.active_workspace().to_string()
    }

    /// Create a new isolated parallel workspace.
    ///
    /// Parameters:
    /// - `name`: Workspace name (lowercase, alphanumeric, hyphens).
    /// - `path`: Directory for the workspace (default: .writ/ws/<name>/).
    /// - `from_workspace`: Create from another workspace's state instead of main.
    ///
    /// Returns workspace info as a dict with name, path, head_seal, spec_count, is_main.
    #[pyo3(signature = (name, path=None, from_workspace=None))]
    fn create_workspace(
        &self,
        py: Python,
        name: &str,
        path: Option<&str>,
        from_workspace: Option<&str>,
    ) -> PyResult<PyObject> {
        let path_buf = path.map(PathBuf::from);
        let info = self
            .inner
            .create_workspace(name, path_buf.as_deref(), from_workspace)
            .map_err(writ_err)?;
        to_pydict(py, &info)
    }

    /// Delete a workspace. Cannot delete "main".
    ///
    /// Parameters:
    /// - `name`: Workspace name to delete.
    /// - `keep_files`: If True, keep the parallel working directory files.
    #[pyo3(signature = (name, keep_files=false))]
    fn delete_workspace(&self, name: &str, keep_files: bool) -> PyResult<()> {
        self.inner
            .delete_workspace(name, keep_files)
            .map_err(writ_err)?;
        Ok(())
    }

    /// List all workspaces.
    ///
    /// Returns a list of dicts, each with: name, path, head_seal, spec_count, is_main.
    fn list_workspaces(&self, py: Python) -> PyResult<PyObject> {
        let workspaces = self.inner.list_workspaces().map_err(writ_err)?;
        to_pydict(py, &workspaces)
    }

    /// Assign a spec to a workspace.
    ///
    /// The workspace must exist. The spec's workspace field is set so it
    /// appears in workspace-scoped context and convergence.
    fn assign_spec_to_workspace(&self, spec_id: &str, workspace: &str) -> PyResult<()> {
        self.inner
            .assign_spec_to_workspace(spec_id, workspace)
            .map_err(writ_err)?;
        Ok(())
    }

    /// Unassign a spec from its workspace, making it globally visible again.
    fn unassign_spec_from_workspace(&self, spec_id: &str) -> PyResult<()> {
        self.inner
            .unassign_spec_from_workspace(spec_id)
            .map_err(writ_err)?;
        Ok(())
    }

    /// Converge work from parallel workspaces back into main.
    ///
    /// Parameters:
    /// - `workspace_names`: List of workspace names to merge. Cannot include "main".
    /// - `strategy`: "three-way-merge" (default), "most-recent", or "escalate".
    /// - `dry_run`: If True, preview without applying.
    ///
    /// Returns a ConvergeAllReport dict with merge results, conflicts, and warnings.
    #[pyo3(signature = (workspace_names, strategy="three-way-merge", dry_run=false))]
    fn converge_workspaces(
        &self,
        py: Python,
        workspace_names: Vec<String>,
        strategy: &str,
        dry_run: bool,
    ) -> PyResult<PyObject> {
        let report = self
            .inner
            .converge_workspaces(&workspace_names, strategy, dry_run)
            .map_err(writ_err)?;
        to_pydict(py, &report)
    }
}

// ---------------------------------------------------------------------------
// Private helpers for PyRepository
// ---------------------------------------------------------------------------

impl PyRepository {
    /// Collect file paths matching filter criteria (mirrors CLI's collect_filtered_paths).
    fn collect_filtered_paths(
        &self,
        spec: Option<&str>,
        agent: Option<&str>,
        completed: bool,
        include_all: bool,
        file: Option<&str>,
    ) -> PyResult<std::collections::HashSet<String>> {
        use std::collections::HashSet;

        // Single file filter — just that path.
        if let Some(path) = file {
            let mut set = HashSet::new();
            set.insert(path.to_string());
            return Ok(set);
        }

        let mut paths = HashSet::new();

        if let Some(spec_id) = spec {
            if let Ok(seals) = self.inner.spec_seals(spec_id) {
                for seal in &seals {
                    for change in &seal.changes {
                        paths.insert(change.path.clone());
                    }
                }
            }
            return Ok(paths);
        }

        if agent.is_some() || completed {
            let seals = self.inner.log_all().map_err(writ_err)?;

            let completed_specs: HashSet<String> = if completed && !include_all {
                self.inner
                    .list_specs()
                    .map_err(writ_err)?
                    .iter()
                    .filter(|s| s.status == writ_core::spec::SpecStatus::Complete)
                    .map(|s| s.id.clone())
                    .collect()
            } else {
                HashSet::new()
            };

            for seal in &seals {
                if let Some(agent_name) = agent {
                    if seal.agent.id != agent_name {
                        continue;
                    }
                }
                if completed && !include_all {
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
}

// ---------------------------------------------------------------------------
// Module registration
// ---------------------------------------------------------------------------

/// Detect agent frameworks in a project directory.
#[pyfunction]
#[pyo3(name = "detect_frameworks")]
fn py_detect_frameworks(py: Python, path: &str) -> PyResult<PyObject> {
    let p = PathBuf::from(path);
    let detections = writ_core::hooks::detect_frameworks(&p);
    to_pydict(py, &detections)
}

/// Install writ hooks for all detected agent frameworks.
#[pyfunction]
#[pyo3(name = "install_hooks")]
fn py_install_hooks(py: Python, path: &str) -> PyResult<PyObject> {
    let p = PathBuf::from(path);
    let results = writ_core::hooks::install_hooks(&p).map_err(writ_err)?;
    to_pydict(py, &results)
}

/// Generate writ skill directories in `.claude/skills/`.
#[pyfunction]
#[pyo3(name = "generate_skills")]
fn py_generate_skills(py: Python, path: &str) -> PyResult<PyObject> {
    let p = PathBuf::from(path);
    let result = writ_core::skills::generate_skills(&p).map_err(writ_err)?;
    to_pydict(py, &result)
}

/// Remove writ skill directories from `.claude/skills/`.
/// Returns a list of removed skill directory names.
#[pyfunction]
#[pyo3(name = "remove_skills")]
fn py_remove_skills(path: &str) -> PyResult<Vec<String>> {
    let p = PathBuf::from(path);
    let removed = writ_core::skills::remove_skills(&p).map_err(writ_err)?;
    Ok(removed)
}

#[pymodule]
#[pyo3(name = "_native")]
fn writ_native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyRepository>()?;
    m.add_class::<PyAgentType>()?;
    m.add_class::<PyTaskStatus>()?;
    m.add_class::<PySpecStatus>()?;
    m.add("WritError", m.py().get_type::<WritError>())?;
    m.add_function(wrap_pyfunction!(py_detect_frameworks, m)?)?;
    m.add_function(wrap_pyfunction!(py_install_hooks, m)?)?;
    m.add_function(wrap_pyfunction!(py_generate_skills, m)?)?;
    m.add_function(wrap_pyfunction!(py_remove_skills, m)?)?;
    Ok(())
}
