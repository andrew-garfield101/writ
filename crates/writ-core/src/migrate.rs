//! Schema versioning and migration for `.writ/` repositories.
//!
//! Each writ repo has a `.writ/version.toml` tracking the on-disk schema version.
//! When `Repository::open()` encounters an older schema, the migration runner
//! upgrades it automatically. Migrations are sequential and idempotent.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{WritError, WritResult};

/// Current schema version. Bump this when the `.writ/` on-disk layout changes.
/// v3 (0.3.0, finding 58): spec records may carry `created_by` and other
/// fields 0.2.x rejects (strict field checking), so a repo opened by 0.3.0
/// is stamped v3 and 0.2.x refuses it ("please update writ") instead of
/// failing on the first spec it reads.
pub const CURRENT_SCHEMA_VERSION: u32 = 3;

/// v4 (0.4.8, mixed versions ruling, option B): a store holding a seal with
/// `origin` or `converged_from` (signed fields an older writ leaves out of
/// the hash, so it would call those seals tampered). Written by the first
/// such seal ([`require_schema`]), never by an open or an init: a store with
/// no worktree seal stays v3 and older writs keep reading it.
pub const WORKTREE_SEAL_SCHEMA_VERSION: u32 = 4;

/// The newest schema this binary reads.
pub const MAX_SUPPORTED_SCHEMA_VERSION: u32 = WORKTREE_SEAL_SCHEMA_VERSION;

/// Raise the store's schema to `schema` when it is lower (never lowers it).
pub fn require_schema(writ_dir: &Path, schema: u32) -> WritResult<()> {
    let mut v = RepoVersion::load(writ_dir)?.unwrap_or_default();
    if v.schema_version < schema {
        v.schema_version = schema;
        v.save(writ_dir)?;
    }
    Ok(())
}

/// The first writ release that reads `schema` (finding 59), for the error an
/// older binary prints.
pub fn min_writ_for_schema(schema: u32) -> String {
    match schema {
        0..=2 => "0.2.0".to_string(),
        3 => "0.3.0".to_string(),
        4 => "0.4.8".to_string(),
        n => format!("a writ release supporting schema v{n}"),
    }
}

/// The start of [`check_schema_supported`]'s refusal, which every writ
/// release from 0.4.5 on prints the same way (findings 313, 314).
pub const SCHEMA_REFUSAL_PREFIX: &str = "this repository uses writ schema v";

/// True when `msg` is a schema refusal, this binary's or an older one's.
pub fn is_schema_refusal(msg: &str) -> bool {
    msg.contains(SCHEMA_REFUSAL_PREFIX) && msg.contains("supports up to v")
}

/// Refuse a repository whose schema is newer than this binary (finding 59).
/// Runs at open, before any spec, index or seal record is parsed.
pub fn check_schema_supported(schema: u32) -> WritResult<()> {
    if schema > MAX_SUPPORTED_SCHEMA_VERSION {
        return Err(WritError::Other(format!(
            "this repository uses writ schema v{schema}; upgrade to {} or newer (this binary is writ {} and supports up to v{MAX_SUPPORTED_SCHEMA_VERSION})",
            min_writ_for_schema(schema),
            env!("CARGO_PKG_VERSION"),
        )));
    }
    Ok(())
}

/// Version metadata stored at `.writ/version.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoVersion {
    /// On-disk schema version (monotonically increasing integer).
    pub schema_version: u32,
    /// Binary version that first created this repository.
    pub created_by: String,
    /// Binary version that last opened this repository.
    pub last_opened_by: String,
    /// Timestamp when the repo was first created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    /// Timestamp of last open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_opened_at: Option<DateTime<Utc>>,
    /// The writ version that last wrote the generated hooks and managed
    /// instruction blocks (`writ init`). `writ doctor` uses it to say
    /// which side is newer when they differ from this writ's. Absent in
    /// stores from before 0.4.8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_by: Option<String>,
}

impl RepoVersion {
    /// Create a new version stamp for a freshly initialized repo.
    pub fn new() -> Self {
        let now = Utc::now();
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            created_by: env!("CARGO_PKG_VERSION").to_string(),
            last_opened_by: env!("CARGO_PKG_VERSION").to_string(),
            created_at: Some(now),
            last_opened_at: Some(now),
            generated_by: None,
        }
    }

    /// Path to the version file inside `.writ/`.
    pub fn path(writ_dir: &Path) -> PathBuf {
        writ_dir.join("version.toml")
    }

    /// Load version metadata from `.writ/version.toml`.
    /// Returns `None` if the file doesn't exist (legacy/pre-versioning repo).
    pub fn load(writ_dir: &Path) -> WritResult<Option<Self>> {
        let path = Self::path(writ_dir);
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read_to_string(&path)?;
        let version: Self = toml::from_str(&data)
            .map_err(|e| WritError::Other(format!("failed to parse version.toml: {e}")))?;
        Ok(Some(version))
    }

    /// Save version metadata to `.writ/version.toml`.
    pub fn save(&self, writ_dir: &Path) -> WritResult<()> {
        let data = toml::to_string_pretty(self)
            .map_err(|e| WritError::Other(format!("failed to serialize version.toml: {e}")))?;
        crate::fsutil::atomic_write(&Self::path(writ_dir), data.as_bytes())
    }
}

impl Default for RepoVersion {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Migration runner
// ---------------------------------------------------------------------------

/// Run all necessary migrations from `from_version` up to `to_version`.
///
/// Each step is idempotent — running a migration on an already-migrated repo
/// is a safe no-op. A backup of `version.toml` is created before starting.
pub fn migrate(writ_dir: &Path, from_version: u32, to_version: u32) -> WritResult<()> {
    if from_version >= to_version {
        return Ok(());
    }

    // Backup existing version file if present.
    let version_path = RepoVersion::path(writ_dir);
    if version_path.exists() {
        let backup = writ_dir.join("version.toml.bak");
        fs::copy(&version_path, &backup)?;
    }

    for step in (from_version + 1)..=to_version {
        eprintln!("writ: migrating .writ schema v{} → v{}", step - 1, step);
        match step {
            1 => migrate_v0_to_v1(writ_dir)?,
            2 => migrate_v1_to_v2(writ_dir)?,
            3 => migrate_v2_to_v3(writ_dir)?,
            _ => {
                return Err(WritError::Other(format!(
                    "unknown migration step: v{} → v{}",
                    step - 1,
                    step
                )));
            }
        }

        // Update version file after each successful step so partial
        // migrations leave the repo at the last good version.
        let mut version = RepoVersion::load(writ_dir)?.unwrap_or_else(RepoVersion::new);
        version.schema_version = step;
        version.last_opened_by = env!("CARGO_PKG_VERSION").to_string();
        version.last_opened_at = Some(Utc::now());
        version.save(writ_dir)?;
    }

    Ok(())
}

/// v0 → v1: Legacy repos created before schema versioning.
///
/// Creates the version file and any directories added since initial release.
fn migrate_v0_to_v1(writ_dir: &Path) -> WritResult<()> {
    // Ensure all expected directories exist (some were added post-launch).
    let dirs = [
        "objects",
        "seals",
        "specs",
        "heads",
        "keys",
        "agents",
        "proposals",
        "security",
        "security/events",
    ];
    for dir in &dirs {
        let p = writ_dir.join(dir);
        if !p.exists() {
            fs::create_dir_all(&p)?;
        }
    }

    // Create HEAD file if missing.
    let head = writ_dir.join("HEAD");
    if !head.exists() {
        fs::write(&head, "")?;
    }

    // If legacy settings.json exists but no config.toml, create a default config.toml.
    let config_toml = writ_dir.join("config.toml");
    let settings_json = writ_dir.join("settings.json");
    if settings_json.exists() && !config_toml.exists() {
        // Create minimal default config — the old settings.json is still loaded
        // by WritSettings for backward compat, this just ensures config.toml exists.
        let default_config = crate::config::ProjectConfig::default();
        default_config.save(writ_dir)?;
    }

    Ok(())
}

/// v2 → v3: no data changes. The bump marks the repo as written by 0.3.0
/// (new optional fields in spec records), which 0.2.x cannot read.
fn migrate_v2_to_v3(_writ_dir: &Path) -> WritResult<()> {
    Ok(())
}

/// v1 → v2: Move flat layout to workspace layout.
///
/// Legacy repos stored `index.json`, `HEAD`, and `heads/` directly under `.writ/`.
/// This migration moves them into `.writ/workspaces/main/` so the repo supports
/// multiple workspaces. Shared state (objects, seals, specs, keys, agents) stays
/// at the `.writ/` root.
///
/// Idempotent: if `.writ/workspaces/main/` already exists and contains the
/// expected files, this is a no-op.
fn migrate_v1_to_v2(writ_dir: &Path) -> WritResult<()> {
    let ws_main = writ_dir.join("workspaces").join("main");

    // If workspace layout already exists with an index, skip — already migrated.
    if ws_main.join("index.json").exists() {
        return Ok(());
    }

    fs::create_dir_all(ws_main.join("heads"))?;

    // Move index.json
    let flat_index = writ_dir.join("index.json");
    if flat_index.exists() {
        fs::copy(&flat_index, ws_main.join("index.json"))?;
        fs::remove_file(&flat_index)?;
    } else {
        // No index at all — create an empty one so the workspace is valid.
        let index = crate::index::Index::default();
        index.save(&ws_main.join("index.json"))?;
    }

    // Move HEAD
    let flat_head = writ_dir.join("HEAD");
    if flat_head.exists() {
        fs::copy(&flat_head, ws_main.join("HEAD"))?;
        fs::remove_file(&flat_head)?;
    } else {
        fs::write(ws_main.join("HEAD"), "")?;
    }

    // Move heads/ directory contents
    let flat_heads = writ_dir.join("heads");
    if flat_heads.is_dir() {
        let entries = fs::read_dir(&flat_heads)?;
        for entry in entries.flatten() {
            let src = entry.path();
            if src.is_file() {
                let name = entry.file_name();
                fs::copy(&src, ws_main.join("heads").join(&name))?;
                fs::remove_file(&src)?;
            }
        }
        // Remove the now-empty flat heads directory.
        // Use remove_dir (not remove_dir_all) so it only succeeds if empty.
        let _ = fs::remove_dir(&flat_heads);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Doctor — repository health checks
// ---------------------------------------------------------------------------

/// Overall result of a doctor check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
    pub passed: usize,
    pub failed: usize,
    pub warnings: usize,
}

/// A single health check result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub message: String,
}

/// Status of a single check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Fail,
    Warning,
}

impl DoctorReport {
    /// Run all health checks against the given `.writ/` directory.
    pub fn run(writ_dir: &Path) -> Self {
        let checks = vec![
            // 1. Version file
            check_version_file(writ_dir),
            // 2. Schema version currency
            check_schema_current(writ_dir),
            // 3. Expected directories
            check_directories(writ_dir),
            // 4. Index file (workspace-aware)
            check_index(writ_dir),
            // 4b. Workspace layout
            check_workspace_layout(writ_dir),
            // 5. Config file
            check_config(writ_dir),
            // 6. Master key
            check_master_key(writ_dir),
            // 7. Spec files
            check_specs(writ_dir),
            // 8. Seal files (sample)
            check_seals(writ_dir),
        ];

        let passed = checks
            .iter()
            .filter(|c| c.status == CheckStatus::Pass)
            .count();
        let failed = checks
            .iter()
            .filter(|c| c.status == CheckStatus::Fail)
            .count();
        let warnings = checks
            .iter()
            .filter(|c| c.status == CheckStatus::Warning)
            .count();

        DoctorReport {
            checks,
            passed,
            failed,
            warnings,
        }
    }

    /// True if all checks passed (no failures).
    pub fn is_healthy(&self) -> bool {
        self.failed == 0
    }
}

// ---------------------------------------------------------------------------
// Individual checks
// ---------------------------------------------------------------------------

fn check_version_file(writ_dir: &Path) -> DoctorCheck {
    let path = RepoVersion::path(writ_dir);
    if !path.exists() {
        return DoctorCheck {
            name: "version_file".into(),
            status: CheckStatus::Warning,
            message: "missing .writ/version.toml (pre-versioning repo)".into(),
        };
    }
    match fs::read_to_string(&path).and_then(|data| {
        toml::from_str::<RepoVersion>(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }) {
        Ok(_) => DoctorCheck {
            name: "version_file".into(),
            status: CheckStatus::Pass,
            message: "version.toml exists and parses".into(),
        },
        Err(e) => DoctorCheck {
            name: "version_file".into(),
            status: CheckStatus::Fail,
            message: format!("version.toml is corrupt: {e}"),
        },
    }
}

fn check_schema_current(writ_dir: &Path) -> DoctorCheck {
    match RepoVersion::load(writ_dir) {
        Ok(Some(v)) if v.schema_version == CURRENT_SCHEMA_VERSION => DoctorCheck {
            name: "schema_version".into(),
            status: CheckStatus::Pass,
            message: format!("schema version {} is current", v.schema_version),
        },
        Ok(Some(v)) if v.schema_version > CURRENT_SCHEMA_VERSION => DoctorCheck {
            name: "schema_version".into(),
            status: CheckStatus::Fail,
            message: format!(
                "schema version {} is newer than this binary supports ({})",
                v.schema_version, CURRENT_SCHEMA_VERSION
            ),
        },
        Ok(Some(v)) => DoctorCheck {
            name: "schema_version".into(),
            status: CheckStatus::Warning,
            message: format!(
                "schema version {} is behind current ({}), migration needed",
                v.schema_version, CURRENT_SCHEMA_VERSION
            ),
        },
        Ok(None) => DoctorCheck {
            name: "schema_version".into(),
            status: CheckStatus::Warning,
            message: "no version file, cannot determine schema version".into(),
        },
        Err(e) => DoctorCheck {
            name: "schema_version".into(),
            status: CheckStatus::Fail,
            message: format!("failed to read version: {e}"),
        },
    }
}

fn check_directories(writ_dir: &Path) -> DoctorCheck {
    // heads/ moved into workspaces/<name>/ in v2 — checked by check_workspace_layout.
    let expected = ["objects", "seals", "specs", "keys", "agents"];
    let mut missing = Vec::new();
    for dir in &expected {
        if !writ_dir.join(dir).is_dir() {
            missing.push(*dir);
        }
    }
    if missing.is_empty() {
        DoctorCheck {
            name: "directories".into(),
            status: CheckStatus::Pass,
            message: "all expected directories present".into(),
        }
    } else {
        DoctorCheck {
            name: "directories".into(),
            status: CheckStatus::Fail,
            message: format!("missing directories: {}", missing.join(", ")),
        }
    }
}

fn check_index(writ_dir: &Path) -> DoctorCheck {
    // Check workspace-aware path first (v2+), fallback to flat (v1).
    let ws_path = writ_dir.join("workspaces").join("main").join("index.json");
    let flat_path = writ_dir.join("index.json");
    let path = if ws_path.exists() {
        ws_path
    } else if flat_path.exists() {
        flat_path
    } else {
        return DoctorCheck {
            name: "index".into(),
            status: CheckStatus::Fail,
            message: "missing index.json (checked workspaces/main/ and root)".into(),
        };
    };
    match fs::read_to_string(&path)
        .map_err(WritError::from)
        .and_then(|data| {
            serde_json::from_str::<crate::index::Index>(&data).map_err(WritError::from)
        }) {
        Ok(_) => DoctorCheck {
            name: "index".into(),
            status: CheckStatus::Pass,
            message: "index.json exists and deserializes".into(),
        },
        Err(e) => DoctorCheck {
            name: "index".into(),
            status: CheckStatus::Fail,
            message: format!("index.json is corrupt: {e}"),
        },
    }
}

fn check_workspace_layout(writ_dir: &Path) -> DoctorCheck {
    let ws_dir = writ_dir.join("workspaces");
    if !ws_dir.is_dir() {
        return DoctorCheck {
            name: "workspace_layout".into(),
            status: CheckStatus::Fail,
            message: "missing .writ/workspaces/ directory".into(),
        };
    }
    let main_dir = ws_dir.join("main");
    if !main_dir.is_dir() {
        return DoctorCheck {
            name: "workspace_layout".into(),
            status: CheckStatus::Fail,
            message: "missing .writ/workspaces/main/ directory".into(),
        };
    }
    let mut missing = Vec::new();
    if !main_dir.join("index.json").exists() {
        missing.push("index.json");
    }
    if !main_dir.join("HEAD").exists() {
        missing.push("HEAD");
    }
    if !main_dir.join("heads").is_dir() {
        missing.push("heads/");
    }
    if missing.is_empty() {
        DoctorCheck {
            name: "workspace_layout".into(),
            status: CheckStatus::Pass,
            message: "workspace layout is valid (main workspace present)".into(),
        }
    } else {
        DoctorCheck {
            name: "workspace_layout".into(),
            status: CheckStatus::Fail,
            message: format!("main workspace missing: {}", missing.join(", ")),
        }
    }
}

fn check_config(writ_dir: &Path) -> DoctorCheck {
    let path = writ_dir.join("config.toml");
    if !path.exists() {
        return DoctorCheck {
            name: "config".into(),
            status: CheckStatus::Pass,
            message: "no config.toml (using defaults)".into(),
        };
    }
    match crate::config::ProjectConfig::load(writ_dir) {
        Ok(_) => DoctorCheck {
            name: "config".into(),
            status: CheckStatus::Pass,
            message: "config.toml exists and parses".into(),
        },
        Err(e) => DoctorCheck {
            name: "config".into(),
            status: CheckStatus::Fail,
            message: format!("config.toml is corrupt: {e}"),
        },
    }
}

fn check_master_key(writ_dir: &Path) -> DoctorCheck {
    let key_path = writ_dir.join("keys").join(".master");
    if key_path.exists() {
        DoctorCheck {
            name: "master_key".into(),
            status: CheckStatus::Pass,
            message: "master key present".into(),
        }
    } else {
        DoctorCheck {
            name: "master_key".into(),
            status: CheckStatus::Fail,
            message: "missing keys/.master".into(),
        }
    }
}

fn check_specs(writ_dir: &Path) -> DoctorCheck {
    let specs_dir = writ_dir.join("specs");
    if !specs_dir.is_dir() {
        return DoctorCheck {
            name: "specs".into(),
            status: CheckStatus::Warning,
            message: "specs directory missing".into(),
        };
    }
    let mut total = 0u32;
    let mut bad = 0u32;
    let entries = match fs::read_dir(&specs_dir) {
        Ok(e) => e,
        Err(e) => {
            return DoctorCheck {
                name: "specs".into(),
                status: CheckStatus::Fail,
                message: format!("cannot read specs/: {e}"),
            };
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            total += 1;
            if let Ok(data) = fs::read_to_string(&path) {
                if serde_json::from_str::<crate::spec::Spec>(&data).is_err() {
                    bad += 1;
                }
            } else {
                bad += 1;
            }
        }
    }
    if bad == 0 {
        DoctorCheck {
            name: "specs".into(),
            status: CheckStatus::Pass,
            message: format!("{total} spec file(s) OK"),
        }
    } else {
        DoctorCheck {
            name: "specs".into(),
            status: CheckStatus::Fail,
            message: format!("{bad}/{total} spec file(s) failed to deserialize"),
        }
    }
}

fn check_seals(writ_dir: &Path) -> DoctorCheck {
    let seals_dir = writ_dir.join("seals");
    if !seals_dir.is_dir() {
        return DoctorCheck {
            name: "seals".into(),
            status: CheckStatus::Warning,
            message: "seals directory missing".into(),
        };
    }
    let entries: Vec<_> = match fs::read_dir(&seals_dir) {
        Ok(e) => e.flatten().collect(),
        Err(e) => {
            return DoctorCheck {
                name: "seals".into(),
                status: CheckStatus::Fail,
                message: format!("cannot read seals/: {e}"),
            };
        }
    };

    let sample_size = 50.min(entries.len());
    let mut checked = 0u32;
    let mut bad = 0u32;
    for entry in entries.iter().take(sample_size) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            checked += 1;
            if let Ok(data) = fs::read_to_string(&path) {
                if serde_json::from_str::<crate::seal::Seal>(&data).is_err() {
                    bad += 1;
                }
            } else {
                bad += 1;
            }
        }
    }
    if bad == 0 {
        DoctorCheck {
            name: "seals".into(),
            status: CheckStatus::Pass,
            message: format!("{checked} seal file(s) sampled, all OK"),
        }
    } else {
        DoctorCheck {
            name: "seals".into(),
            status: CheckStatus::Fail,
            message: format!("{bad}/{checked} sampled seal file(s) failed to deserialize"),
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_minimal_writ_dir(tmp: &TempDir) -> PathBuf {
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(writ_dir.join("objects")).unwrap();
        fs::create_dir_all(writ_dir.join("seals")).unwrap();
        fs::create_dir_all(writ_dir.join("specs")).unwrap();
        fs::create_dir_all(writ_dir.join("keys")).unwrap();
        fs::create_dir_all(writ_dir.join("agents")).unwrap();
        // Workspace layout (v2)
        let ws_main = writ_dir.join("workspaces").join("main");
        fs::create_dir_all(ws_main.join("heads")).unwrap();
        fs::write(ws_main.join("HEAD"), "").unwrap();
        fs::write(ws_main.join("index.json"), r#"{"entries":{}}"#).unwrap();
        // Master key placeholder (KeyStore stores at keys/.master)
        fs::write(writ_dir.join("keys").join(".master"), "fake-key").unwrap();
        writ_dir
    }

    #[test]
    fn test_repo_version_new_sets_current_schema() {
        let v = RepoVersion::new();
        assert_eq!(v.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(v.created_by, env!("CARGO_PKG_VERSION"));
        assert!(v.created_at.is_some());
    }

    #[test]
    fn test_repo_version_toml_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();

        let original = RepoVersion::new();
        original.save(&writ_dir).unwrap();

        let loaded = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(loaded.schema_version, original.schema_version);
        assert_eq!(loaded.created_by, original.created_by);
    }

    #[test]
    fn test_load_missing_returns_none() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();

        let result = RepoVersion::load(&writ_dir).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn test_migrate_v0_to_v1_creates_dirs_and_version() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();
        // Only create the bare minimum (simulating a legacy repo)
        fs::create_dir_all(writ_dir.join("objects")).unwrap();
        fs::create_dir_all(writ_dir.join("seals")).unwrap();
        fs::create_dir_all(writ_dir.join("specs")).unwrap();

        migrate(&writ_dir, 0, 1).unwrap();

        // Directories created
        assert!(writ_dir.join("proposals").is_dir());
        assert!(writ_dir.join("security").is_dir());
        assert!(writ_dir.join("security/events").is_dir());
        assert!(writ_dir.join("heads").is_dir());
        assert!(writ_dir.join("keys").is_dir());
        assert!(writ_dir.join("agents").is_dir());
        assert!(writ_dir.join("HEAD").exists());

        // Version file written
        let v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(v.schema_version, 1);
    }

    #[test]
    fn test_migrate_idempotent() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();
        fs::create_dir_all(writ_dir.join("objects")).unwrap();

        migrate(&writ_dir, 0, 1).unwrap();
        // Run again — should succeed without error
        let v1 = RepoVersion::load(&writ_dir).unwrap().unwrap();
        migrate(&writ_dir, 0, 1).unwrap();
        let v2 = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(v1.schema_version, v2.schema_version);
    }

    #[test]
    fn test_migrate_noop_when_current() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();

        // Already at v1, migrating 1→1 is a no-op
        migrate(&writ_dir, 1, 1).unwrap();
        // No version file created (nothing ran)
        assert!(RepoVersion::load(&writ_dir).unwrap().is_none());
    }

    #[test]
    fn test_migrate_creates_backup() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();

        // Write a fake version file first
        let v = RepoVersion {
            schema_version: 0,
            created_by: "0.0.1".into(),
            last_opened_by: "0.0.1".into(),
            created_at: None,
            last_opened_at: None,
            generated_by: None,
        };
        v.save(&writ_dir).unwrap();

        // Create minimal dirs for migration to succeed
        fs::create_dir_all(writ_dir.join("objects")).unwrap();

        migrate(&writ_dir, 0, 1).unwrap();
        assert!(writ_dir.join("version.toml.bak").exists());
    }

    #[test]
    fn test_doctor_healthy_repo() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        let report = DoctorReport::run(&writ_dir);
        assert!(
            report.is_healthy(),
            "failures: {:?}",
            report
                .checks
                .iter()
                .filter(|c| c.status == CheckStatus::Fail)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_doctor_missing_directory() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // Remove a required directory
        fs::remove_dir_all(writ_dir.join("objects")).unwrap();

        let report = DoctorReport::run(&writ_dir);
        assert!(!report.is_healthy());
        let dir_check = report
            .checks
            .iter()
            .find(|c| c.name == "directories")
            .unwrap();
        assert_eq!(dir_check.status, CheckStatus::Fail);
        assert!(dir_check.message.contains("objects"));
    }

    #[test]
    fn test_doctor_corrupt_index() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // Corrupt the workspace index (v2 layout)
        fs::write(
            writ_dir.join("workspaces").join("main").join("index.json"),
            "not json",
        )
        .unwrap();

        let report = DoctorReport::run(&writ_dir);
        let idx = report.checks.iter().find(|c| c.name == "index").unwrap();
        assert_eq!(idx.status, CheckStatus::Fail);
    }

    #[test]
    fn test_doctor_missing_version_is_warning() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        // No version.toml written

        let report = DoctorReport::run(&writ_dir);
        let ver = report
            .checks
            .iter()
            .find(|c| c.name == "version_file")
            .unwrap();
        assert_eq!(ver.status, CheckStatus::Warning);
    }

    #[test]
    fn test_doctor_corrupt_spec() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        fs::write(writ_dir.join("specs").join("bad.json"), "not a spec").unwrap();

        let report = DoctorReport::run(&writ_dir);
        let spec_check = report.checks.iter().find(|c| c.name == "specs").unwrap();
        assert_eq!(spec_check.status, CheckStatus::Fail);
    }

    // -----------------------------------------------------------------------
    // UPG.9: Version stamp tests (Bri)
    // -----------------------------------------------------------------------

    #[test]
    fn test_init_creates_version_toml() {
        let tmp = TempDir::new().unwrap();
        let repo = crate::repo::Repository::init(tmp.path()).unwrap();
        let writ_dir = tmp.path().join(".writ");

        let version = RepoVersion::load(&writ_dir).unwrap();
        assert!(version.is_some(), "init() should create version.toml");

        let v = version.unwrap();
        assert_eq!(v.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(v.created_by, env!("CARGO_PKG_VERSION"));
        assert!(v.created_at.is_some());
        drop(repo);
    }

    #[test]
    fn test_open_rejects_future_schema_version() {
        let tmp = TempDir::new().unwrap();
        let _repo = crate::repo::Repository::init(tmp.path()).unwrap();
        drop(_repo);

        // Manually bump schema_version to a future value
        let writ_dir = tmp.path().join(".writ");
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        v.schema_version = CURRENT_SCHEMA_VERSION + 99;
        v.save(&writ_dir).unwrap();

        let result = crate::repo::Repository::open(tmp.path());
        assert!(result.is_err());
        match result {
            Err(e) => {
                let err_msg = format!("{e}");
                assert!(
                    err_msg.contains("upgrade to"),
                    "error should tell user to upgrade: {err_msg}"
                );
            }
            Ok(_) => panic!("expected error for future schema version"),
        }
    }

    #[test]
    fn test_open_updates_last_opened_by() {
        let tmp = TempDir::new().unwrap();
        let _repo = crate::repo::Repository::init(tmp.path()).unwrap();
        drop(_repo);

        let writ_dir = tmp.path().join(".writ");

        // Manually change last_opened_by to something else
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        v.last_opened_by = "old-binary".into();
        v.save(&writ_dir).unwrap();

        // Re-open — should update last_opened_by
        let _repo2 = crate::repo::Repository::open(tmp.path()).unwrap();
        drop(_repo2);

        let v2 = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(v2.last_opened_by, env!("CARGO_PKG_VERSION"));
        assert!(v2.last_opened_at.is_some());
    }

    #[test]
    fn test_created_by_preserved_across_opens() {
        let tmp = TempDir::new().unwrap();
        let _repo = crate::repo::Repository::init(tmp.path()).unwrap();
        drop(_repo);

        let writ_dir = tmp.path().join(".writ");

        // Manually set created_by to an older version
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        let original_created_by = "0.0.1-alpha".to_string();
        v.created_by = original_created_by.clone();
        v.save(&writ_dir).unwrap();

        // Re-open — should NOT change created_by
        let _repo2 = crate::repo::Repository::open(tmp.path()).unwrap();
        drop(_repo2);

        let v2 = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(v2.created_by, original_created_by);
        // But last_opened_by should be updated
        assert_eq!(v2.last_opened_by, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn test_repo_version_default_matches_new() {
        let v1 = RepoVersion::new();
        let v2 = RepoVersion::default();
        assert_eq!(v1.schema_version, v2.schema_version);
        assert_eq!(v1.created_by, v2.created_by);
    }

    // -----------------------------------------------------------------------
    // UPG.10: Migration runner tests (Bri)
    // -----------------------------------------------------------------------

    #[test]
    fn test_migrate_unknown_step_returns_error() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();

        // Try migrating to a version beyond what's implemented
        let result = migrate(&writ_dir, 1, 99);
        assert!(result.is_err());
        let err_msg = format!("{}", result.unwrap_err());
        assert!(err_msg.contains("unknown migration step"));
    }

    #[test]
    fn test_legacy_repo_opens_via_auto_migration() {
        let tmp = TempDir::new().unwrap();

        // Build a legacy repo manually (no version.toml, minimal dirs)
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(writ_dir.join("objects")).unwrap();
        fs::create_dir_all(writ_dir.join("seals")).unwrap();
        fs::create_dir_all(writ_dir.join("specs")).unwrap();
        fs::create_dir_all(writ_dir.join("heads")).unwrap();
        fs::create_dir_all(writ_dir.join("keys")).unwrap();
        fs::create_dir_all(writ_dir.join("agents")).unwrap();
        fs::write(writ_dir.join("HEAD"), "").unwrap();
        fs::write(writ_dir.join("index.json"), r#"{"entries":{}}"#).unwrap();

        // Set up crypto (Repository::open expects master key)
        let ks = crate::keystore::KeyStore::open(&writ_dir);
        ks.ensure_master_key().unwrap();

        // No version.toml — this is a legacy repo
        assert!(!RepoVersion::path(&writ_dir).exists());

        // Open should auto-migrate from v0 → v1
        let repo = crate::repo::Repository::open(tmp.path()).unwrap();
        drop(repo);

        // After auto-migration, version.toml should exist at v1
        let v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(v.schema_version, CURRENT_SCHEMA_VERSION);

        // Migration should have created proposals/ and security/
        assert!(writ_dir.join("proposals").is_dir());
        assert!(writ_dir.join("security").is_dir());
    }

    #[test]
    fn test_migrate_backup_preserves_original_content() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(&writ_dir).unwrap();
        fs::create_dir_all(writ_dir.join("objects")).unwrap();

        let original = RepoVersion {
            schema_version: 0,
            created_by: "0.0.1-ancient".into(),
            last_opened_by: "0.0.1-ancient".into(),
            created_at: None,
            last_opened_at: None,
            generated_by: None,
        };
        original.save(&writ_dir).unwrap();
        let original_content = fs::read_to_string(RepoVersion::path(&writ_dir)).unwrap();

        migrate(&writ_dir, 0, 1).unwrap();

        // Backup should contain the original content
        let backup_content = fs::read_to_string(writ_dir.join("version.toml.bak")).unwrap();
        assert_eq!(backup_content, original_content);

        // But the actual file should be updated
        let updated = RepoVersion::load(&writ_dir).unwrap().unwrap();
        assert_eq!(updated.schema_version, 1);
    }

    // -----------------------------------------------------------------------
    // UPG.11: Doctor tests (Bri)
    // -----------------------------------------------------------------------

    #[test]
    fn test_doctor_on_fresh_init() {
        // BRI-UPG1 fixed: doctor now checks keys/.master (matching KeyStore)
        let tmp = TempDir::new().unwrap();
        let _repo = crate::repo::Repository::init(tmp.path()).unwrap();
        let writ_dir = tmp.path().join(".writ");

        let report = DoctorReport::run(&writ_dir);
        assert_eq!(report.checks.len(), 9);

        // All checks should pass on a fresh init
        for check in &report.checks {
            assert!(
                check.status != CheckStatus::Fail,
                "check '{}' unexpectedly failed: {}",
                check.name,
                check.message
            );
        }
        assert!(report.is_healthy());
        drop(_repo);
    }

    #[test]
    fn test_doctor_report_serialization_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        let report = DoctorReport::run(&writ_dir);

        // Serialize to JSON and back
        let json = serde_json::to_string(&report).unwrap();
        let deserialized: DoctorReport = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.passed, report.passed);
        assert_eq!(deserialized.failed, report.failed);
        assert_eq!(deserialized.warnings, report.warnings);
        assert_eq!(deserialized.checks.len(), report.checks.len());
    }

    #[test]
    fn test_doctor_corrupt_config() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        fs::write(writ_dir.join("config.toml"), "not valid toml {{{{").unwrap();

        let report = DoctorReport::run(&writ_dir);
        let cfg = report.checks.iter().find(|c| c.name == "config").unwrap();
        assert_eq!(cfg.status, CheckStatus::Fail);
        assert!(cfg.message.contains("corrupt"));
    }

    #[test]
    fn test_doctor_missing_master_key() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // make_minimal_writ_dir writes keys/.master — just remove it
        fs::remove_file(writ_dir.join("keys").join(".master")).unwrap();

        let report = DoctorReport::run(&writ_dir);
        let key = report
            .checks
            .iter()
            .find(|c| c.name == "master_key")
            .unwrap();
        assert_eq!(key.status, CheckStatus::Fail);
        assert!(key.message.contains(".master"));
    }

    #[test]
    fn test_doctor_corrupt_seal() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        fs::write(writ_dir.join("seals").join("bad-seal.json"), "not a seal").unwrap();

        let report = DoctorReport::run(&writ_dir);
        let seal_check = report.checks.iter().find(|c| c.name == "seals").unwrap();
        assert_eq!(seal_check.status, CheckStatus::Fail);
    }

    #[test]
    fn test_doctor_missing_index() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // Remove the workspace-layout index.json
        fs::remove_file(writ_dir.join("workspaces").join("main").join("index.json")).unwrap();

        let report = DoctorReport::run(&writ_dir);
        let idx = report.checks.iter().find(|c| c.name == "index").unwrap();
        assert_eq!(idx.status, CheckStatus::Fail);
        assert!(idx.message.contains("missing"));
    }

    #[test]
    fn test_doctor_no_config_is_pass() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // Ensure no config.toml exists
        let config_path = writ_dir.join("config.toml");
        if config_path.exists() {
            fs::remove_file(&config_path).unwrap();
        }

        let report = DoctorReport::run(&writ_dir);
        let cfg = report.checks.iter().find(|c| c.name == "config").unwrap();
        assert_eq!(cfg.status, CheckStatus::Pass);
        assert!(cfg.message.contains("defaults"));
    }

    #[test]
    fn test_doctor_future_schema_is_fail() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);

        let mut v = RepoVersion::new();
        v.schema_version = CURRENT_SCHEMA_VERSION + 10;
        v.save(&writ_dir).unwrap();

        let report = DoctorReport::run(&writ_dir);
        let schema = report
            .checks
            .iter()
            .find(|c| c.name == "schema_version")
            .unwrap();
        assert_eq!(schema.status, CheckStatus::Fail);
        assert!(schema.message.contains("newer"));
    }

    #[test]
    fn test_doctor_check_count() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        let report = DoctorReport::run(&writ_dir);
        assert_eq!(report.checks.len(), 9, "doctor should run exactly 9 checks");
        assert_eq!(
            report.passed + report.failed + report.warnings,
            9,
            "counts should sum to 9"
        );
    }

    // -----------------------------------------------------------------------
    // WS.2: Flat-to-workspace migration tests (Haris)
    // -----------------------------------------------------------------------

    /// Helper: create a flat-layout (v1) writ dir with index.json, HEAD, and
    /// heads/ at the .writ/ root. No workspaces/ directory.
    fn make_flat_writ_dir(tmp: &TempDir) -> PathBuf {
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(writ_dir.join("objects")).unwrap();
        fs::create_dir_all(writ_dir.join("seals")).unwrap();
        fs::create_dir_all(writ_dir.join("specs")).unwrap();
        fs::create_dir_all(writ_dir.join("heads")).unwrap();
        fs::create_dir_all(writ_dir.join("keys")).unwrap();
        fs::create_dir_all(writ_dir.join("agents")).unwrap();
        fs::write(writ_dir.join("HEAD"), "abc123").unwrap();
        fs::write(
            writ_dir.join("index.json"),
            r#"{"entries":{"src/main.rs":{"hash":"deadbeef","size":100}}}"#,
        )
        .unwrap();
        // Spec heads
        fs::write(writ_dir.join("heads").join("auth"), "seal-auth-1").unwrap();
        fs::write(writ_dir.join("heads").join("payments"), "seal-pay-1").unwrap();
        // Master key
        fs::write(writ_dir.join("keys").join(".master"), "fake-key").unwrap();
        // Version stamp at v1
        let mut v = RepoVersion::new();
        v.schema_version = 1;
        v.save(&writ_dir).unwrap();
        writ_dir
    }

    #[test]
    fn test_ws2_flat_layout_auto_migrates() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);

        migrate(&writ_dir, 1, 2).unwrap();

        let ws_main = writ_dir.join("workspaces").join("main");
        assert!(ws_main.join("index.json").exists());
        assert!(ws_main.join("HEAD").exists());
        assert!(ws_main.join("heads").is_dir());
        // Flat files should be gone
        assert!(!writ_dir.join("index.json").exists());
        assert!(!writ_dir.join("HEAD").exists());
    }

    #[test]
    fn test_ws2_migrated_index_content_preserved() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);

        migrate(&writ_dir, 1, 2).unwrap();

        let ws_index = writ_dir.join("workspaces").join("main").join("index.json");
        let data = fs::read_to_string(&ws_index).unwrap();
        assert!(data.contains("src/main.rs"));
        assert!(data.contains("deadbeef"));
    }

    #[test]
    fn test_ws2_migrated_head_content_preserved() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);

        migrate(&writ_dir, 1, 2).unwrap();

        let ws_head = writ_dir.join("workspaces").join("main").join("HEAD");
        let content = fs::read_to_string(&ws_head).unwrap();
        assert_eq!(content.trim(), "abc123");
    }

    #[test]
    fn test_ws2_migrated_spec_heads_preserved() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);

        migrate(&writ_dir, 1, 2).unwrap();

        let ws_heads = writ_dir.join("workspaces").join("main").join("heads");
        let auth = fs::read_to_string(ws_heads.join("auth")).unwrap();
        assert_eq!(auth.trim(), "seal-auth-1");
        let pay = fs::read_to_string(ws_heads.join("payments")).unwrap();
        assert_eq!(pay.trim(), "seal-pay-1");
        // Flat heads dir should be removed (it was emptied)
        assert!(!writ_dir.join("heads").is_dir());
    }

    #[test]
    fn test_ws2_already_migrated_skips() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);

        // First migration
        migrate(&writ_dir, 1, 2).unwrap();
        let ws_index = writ_dir.join("workspaces").join("main").join("index.json");
        let content_after_first = fs::read_to_string(&ws_index).unwrap();

        // Second migration — should be a no-op
        migrate(&writ_dir, 1, 2).unwrap();
        let content_after_second = fs::read_to_string(&ws_index).unwrap();
        assert_eq!(content_after_first, content_after_second);
    }

    #[test]
    fn test_ws2_idempotent_run_twice() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);

        migrate(&writ_dir, 1, 2).unwrap();
        // Run again from v1 — the idempotency check inside migrate_v1_to_v2
        // sees the workspace index already exists and skips.
        migrate_v1_to_v2(&writ_dir).unwrap();

        let ws_main = writ_dir.join("workspaces").join("main");
        assert!(ws_main.join("index.json").exists());
        assert!(ws_main.join("HEAD").exists());
    }

    #[test]
    fn test_ws2_missing_head_handled() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);
        // Remove HEAD to simulate partial corruption
        fs::remove_file(writ_dir.join("HEAD")).unwrap();

        migrate(&writ_dir, 1, 2).unwrap();

        // Should create an empty HEAD in workspace
        let ws_head = writ_dir.join("workspaces").join("main").join("HEAD");
        assert!(ws_head.exists());
        assert!(fs::read_to_string(&ws_head).unwrap().is_empty());
    }

    #[test]
    fn test_ws2_missing_index_handled() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_flat_writ_dir(&tmp);
        // Remove index.json to simulate partial corruption
        fs::remove_file(writ_dir.join("index.json")).unwrap();

        migrate(&writ_dir, 1, 2).unwrap();

        // Should create a default empty index in workspace
        let ws_index = writ_dir.join("workspaces").join("main").join("index.json");
        assert!(ws_index.exists());
        let data = fs::read_to_string(&ws_index).unwrap();
        let idx: crate::index::Index = serde_json::from_str(&data).unwrap();
        assert!(idx.entries.is_empty());
    }

    #[test]
    fn test_ws2_no_seals_fresh_repo() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = tmp.path().join(".writ");
        fs::create_dir_all(writ_dir.join("objects")).unwrap();
        fs::create_dir_all(writ_dir.join("seals")).unwrap();
        fs::create_dir_all(writ_dir.join("specs")).unwrap();
        fs::create_dir_all(writ_dir.join("heads")).unwrap();
        fs::create_dir_all(writ_dir.join("keys")).unwrap();
        fs::create_dir_all(writ_dir.join("agents")).unwrap();
        fs::write(writ_dir.join("HEAD"), "").unwrap();
        fs::write(writ_dir.join("index.json"), r#"{"entries":{}}"#).unwrap();

        migrate(&writ_dir, 1, 2).unwrap();

        let ws_main = writ_dir.join("workspaces").join("main");
        assert!(ws_main.join("index.json").exists());
        assert!(ws_main.join("HEAD").exists());
    }

    #[test]
    fn test_ws2_doctor_missing_workspace_dir() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // Remove workspace directory entirely
        fs::remove_dir_all(writ_dir.join("workspaces")).unwrap();

        let report = DoctorReport::run(&writ_dir);
        let ws_check = report
            .checks
            .iter()
            .find(|c| c.name == "workspace_layout")
            .unwrap();
        assert_eq!(ws_check.status, CheckStatus::Fail);
        assert!(ws_check.message.contains("workspaces"));
    }

    #[test]
    fn test_ws2_doctor_corrupted_workspace_layout() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        // Remove index.json from workspace to simulate corruption
        fs::remove_file(writ_dir.join("workspaces").join("main").join("index.json")).unwrap();

        let report = DoctorReport::run(&writ_dir);
        let ws_check = report
            .checks
            .iter()
            .find(|c| c.name == "workspace_layout")
            .unwrap();
        assert_eq!(ws_check.status, CheckStatus::Fail);
        assert!(ws_check.message.contains("index.json"));
    }

    #[test]
    fn test_ws2_doctor_healthy_workspace() {
        let tmp = TempDir::new().unwrap();
        let writ_dir = make_minimal_writ_dir(&tmp);
        RepoVersion::new().save(&writ_dir).unwrap();

        let report = DoctorReport::run(&writ_dir);
        let ws_check = report
            .checks
            .iter()
            .find(|c| c.name == "workspace_layout")
            .unwrap();
        assert_eq!(ws_check.status, CheckStatus::Pass);
    }
}

#[cfg(test)]
mod v3_tests {
    use super::*;

    #[test]
    fn v2_repo_migrates_to_v3_and_a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        crate::Repository::init(dir.path()).unwrap();
        let writ_dir = dir.path().join(".writ");
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        v.schema_version = 2;
        v.save(&writ_dir).unwrap();

        crate::Repository::open(dir.path()).unwrap();

        assert_eq!(
            RepoVersion::load(&writ_dir)
                .unwrap()
                .unwrap()
                .schema_version,
            3
        );
        // v4 (worktree seals, 0.4.8) is read; v5 is refused.
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        v.schema_version = 4;
        v.save(&writ_dir).unwrap();
        crate::Repository::open(dir.path()).unwrap();
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        v.schema_version = 5;
        v.save(&writ_dir).unwrap();
        let err = crate::Repository::open(dir.path()).err().unwrap();
        assert!(
            err.to_string()
                .contains("this repository uses writ schema v5; upgrade to"),
            "{err}"
        );
    }
}

#[cfg(test)]
mod finding_59_tests {
    use super::*;

    #[test]
    fn newer_schema_message_names_the_schema_and_release() {
        let msg = check_schema_supported(MAX_SUPPORTED_SCHEMA_VERSION + 1)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("upgrade to"), "{msg}");
        assert_eq!(min_writ_for_schema(3), "0.3.0");
        assert_eq!(min_writ_for_schema(4), "0.4.8");
        assert!(check_schema_supported(CURRENT_SCHEMA_VERSION).is_ok());
        assert!(check_schema_supported(WORKTREE_SEAL_SCHEMA_VERSION).is_ok());
    }

    #[test]
    fn schema_check_runs_before_a_spec_record_is_parsed() {
        let dir = tempfile::tempdir().unwrap();
        crate::Repository::init(dir.path()).unwrap();
        let writ_dir = dir.path().join(".writ");
        // A spec record no version can parse, and a newer schema: the
        // schema error must win, so the user sees "upgrade", not serde.
        std::fs::write(writ_dir.join("specs").join("broken.json"), "{not json").unwrap();
        let mut v = RepoVersion::load(&writ_dir).unwrap().unwrap();
        v.schema_version = MAX_SUPPORTED_SCHEMA_VERSION + 1;
        v.save(&writ_dir).unwrap();

        let err = crate::Repository::open(dir.path())
            .err()
            .unwrap()
            .to_string();

        assert!(err.contains("uses writ schema"), "{err}");
    }

    #[test]
    fn records_with_unknown_fields_parse_seals_stay_strict() {
        let spec = r#"{"id":"s","title":"t","description":"","status":"pending",
            "created_at":"2026-10-05T00:00:00Z","updated_at":"2026-10-05T00:00:00Z",
            "field_from_the_future":1}"#;
        let spec: crate::spec::Spec = serde_json::from_str(spec).unwrap();
        assert_eq!(spec.id, "s");
        let index = r#"{"entries":{},"field_from_the_future":true}"#;
        serde_json::from_str::<crate::index::Index>(index).unwrap();
        let agent = r#"{"id":"a","agent_type":"agent","field_from_the_future":1}"#;
        assert!(serde_json::from_str::<crate::seal::AgentIdentity>(agent).is_err());
    }
}
