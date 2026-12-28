//! Sprint 12 item 5: one git note per commit `writ finish` makes, under
//! `refs/notes/writ`, for tools that read git notes. Writ never reads it
//! back: specs, seals, receipts and survival stay in `.writ/`.
//!
//! Field list: TEAM_WRIT_DOCS/docs/sprints/sprint-12-inputs/djo-notes-interop.md
//! section 0; writer rules: haris-worktree-convergence-design.md section 8.
//! Agent ids only; no git identity, no prompts, no closing summaries.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::error::WritResult;
use crate::receipt::SurvivalLine;
use crate::Repository;

/// The notes ref writ writes.
pub const NOTES_REF: &str = "refs/notes/writ";
/// The note format.
pub const NOTE_FORMAT: u64 = 1;
/// The size a note aims to stay within (bytes, newline included).
pub const NOTE_CAP: usize = 64 * 1024;
/// Titles are cut to this many characters at the last truncation step.
pub const TITLE_CAP: usize = 120;

/// The worktree part of a note: what the finish folded and skipped. Only
/// the last commit of a finish carries it; earlier notes get `[]`.
#[derive(Debug, Clone, Default)]
pub struct NoteWorktrees {
    /// One `converged` entry per converge seal ([`converged_entry`]).
    pub converged: Vec<Value>,
    /// `(worktree, reason word)` per skipped worktree.
    pub skipped: Vec<(String, String)>,
}

/// Whether finish writes notes: `[notes] write` in `.writ/config.toml`,
/// default true (an unreadable file reads as true).
pub fn notes_enabled(writ_dir: &Path) -> bool {
    std::fs::read_to_string(writ_dir.join("config.toml"))
        .ok()
        .and_then(|t| toml::from_str::<crate::config::ProjectConfig>(&t).ok())
        .and_then(|c| c.notes)
        .is_none_or(|n| n.write)
}

/// The `converged` entry for converge seal `seal_id`: the seal's
/// `converged_from` names plus the seal itself. None when the seal cannot
/// be read or is not a converge seal.
pub fn converged_entry(repo: &Repository, seal_id: &str) -> Option<Value> {
    let seal = repo.load_seal(seal_id).ok()?;
    let c = seal.converged_from?;
    Some(json!({
        "worktree": c.worktree,
        "branch": c.branch,
        "base_commit": c.base_commit,
        "left_seal": c.left_seal,
        "right_seal": c.right_seal,
        "converge_seal": seal.id,
        "resolutions": c.resolutions,
    }))
}

/// The survival verdict word: `forced` when `--force` went over lost
/// lines, `not_run` when nothing was sealed or no finish recorded it,
/// else `green` or `red`.
fn verdict(s: &SurvivalLine) -> &'static str {
    if !s.recorded || (s.specs == 0 && s.checked == 0 && s.added.is_none()) {
        "not_run"
    } else if s.lost > 0 && s.forced {
        "forced"
    } else if s.lost > 0 {
        "red"
    } else {
        "green"
    }
}

/// Inputs for one commit's note.
pub struct NoteInput<'a> {
    /// The sha finish made.
    pub commit: &'a str,
    /// The specs this commit carries.
    pub spec_ids: &'a [String],
    /// The survival gate's result for this finish.
    pub survival: &'a SurvivalLine,
    /// Finish's exit status (1 when it skipped a worktree).
    pub exit: i32,
    /// The worktree part (empty for every commit but the last).
    pub worktrees: &'a NoteWorktrees,
}

/// Build the note: compact JSON, keys sorted, one trailing newline, within
/// [`NOTE_CAP`] when the drop order allows (section 8.3).
pub fn build_note(repo: &Repository, input: &NoteInput<'_>) -> WritResult<String> {
    let all = repo.list_specs()?;
    let mut specs: Vec<Value> = Vec::new();
    let mut seals: BTreeMap<String, Value> = BTreeMap::new();
    let mut paths: BTreeMap<String, Vec<(chrono::DateTime<chrono::Utc>, String)>> = BTreeMap::new();
    for id in input.spec_ids {
        let Some(spec) = all.iter().find(|s| &s.id == id) else {
            continue;
        };
        let mut agents: Vec<String> = Vec::new();
        for sid in &spec.sealed_by {
            let Ok(seal) = repo.load_seal(sid) else {
                continue;
            };
            if !agents.contains(&seal.agent.id) {
                agents.push(seal.agent.id.clone());
            }
            seals.insert(
                seal.id.clone(),
                json!({"spec": spec.id, "agent": seal.agent.id}),
            );
            for c in &seal.changes {
                let list = paths.entry(c.path.clone()).or_default();
                if !list.iter().any(|(_, s)| s == &seal.id) {
                    list.push((seal.timestamp, seal.id.clone()));
                }
            }
        }
        agents.sort();
        specs.push(json!({"id": spec.id, "title": spec.title, "agents": agents}));
    }
    let paths: Map<String, Value> = paths
        .into_iter()
        .map(|(p, mut list)| {
            list.sort();
            let ids: Vec<Value> = list.into_iter().map(|(_, s)| Value::String(s)).collect();
            (p, Value::Array(ids))
        })
        .collect();
    let as_of = std::fs::read_to_string(repo.writ_dir().join("workspaces/main/HEAD"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let schema = crate::migrate::RepoVersion::load(repo.writ_dir())
        .ok()
        .flatten()
        .map(|v| v.schema_version)
        .unwrap_or(crate::migrate::CURRENT_SCHEMA_VERSION);
    let s = input.survival;
    let mut note = json!({
        "format": NOTE_FORMAT,
        "writ": env!("CARGO_PKG_VERSION"),
        "schema": schema,
        "finish_commit": input.commit,
        "exit": input.exit,
        "specs": specs,
        "seals": seals,
        "paths": paths,
        "survival": {
            "verdict": verdict(s),
            "tier": "finish",
            "checked": s.checked,
            "lost": s.lost,
            "superseded": s.superseded,
            "as_of": as_of,
        },
        "converged": input.worktrees.converged,
        "skipped": input
            .worktrees
            .skipped
            .iter()
            .map(|(w, r)| json!({"worktree": w, "reason": r}))
            .collect::<Vec<_>>(),
        "truncated": [],
    });
    Ok(capped(&mut note))
}

/// Serialise `note`, applying the drop order while it is over the cap:
/// `paths` to counts, then `seals` removed, then titles cut. Each step is
/// named in `truncated` (`[]` when nothing was dropped). Specs, survival,
/// worktrees and exit stay.
fn capped(note: &mut Value) -> String {
    let mut out = render(note);
    let mut truncated: Vec<&str> = Vec::new();
    let steps: [(&str, fn(&mut Value)); 3] = [
        ("paths", |n| {
            if let Some(m) = n["paths"].as_object_mut() {
                for v in m.values_mut() {
                    let count = v.as_array().map_or(0, Vec::len);
                    *v = json!(count);
                }
            }
        }),
        ("seals", |n| {
            if let Some(m) = n.as_object_mut() {
                m.remove("seals");
            }
        }),
        ("titles", |n| {
            if let Some(specs) = n["specs"].as_array_mut() {
                for s in specs {
                    if let Some(t) = s["title"].as_str() {
                        if t.chars().count() > TITLE_CAP {
                            s["title"] = json!(t.chars().take(TITLE_CAP).collect::<String>());
                        }
                    }
                }
            }
        }),
    ];
    for (name, step) in steps {
        if out.len() <= NOTE_CAP {
            break;
        }
        step(note);
        truncated.push(name);
        note["truncated"] = json!(truncated);
        out = render(note);
    }
    out
}

/// Compact JSON with every object's keys sorted, and one newline.
fn render(v: &Value) -> String {
    let mut s = serde_json::to_string(&sorted(v)).unwrap_or_else(|_| "{}".to_string());
    s.push('\n');
    s
}

fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for k in keys {
                out.insert(k.clone(), sorted(&m[k]));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(lost: usize, forced: bool) -> SurvivalLine {
        let mut s = SurvivalLine::nothing_sealed();
        s.specs = 1;
        s.checked = 4;
        s.added = Some(4);
        s.lost = lost;
        s.forced = forced;
        s
    }

    #[test]
    fn n_verdict_words() {
        assert_eq!(verdict(&SurvivalLine::nothing_sealed()), "not_run");
        assert_eq!(verdict(&line(0, false)), "green");
        assert_eq!(verdict(&line(2, false)), "red");
        assert_eq!(verdict(&line(2, true)), "forced");
    }

    /// N10 (core): sorted keys at every depth, compact, one newline, the
    /// same bytes for the same value.
    #[test]
    fn n10_render_is_canonical() {
        let v = json!({"b": {"z": 1, "a": [{"y": 2, "x": 3}]}, "a": "s"});
        let r = render(&v);
        assert_eq!(
            r,
            "{\"a\":\"s\",\"b\":{\"a\":[{\"x\":3,\"y\":2}],\"z\":1}}\n"
        );
        assert_eq!(render(&v), r);
    }

    /// N7 (core): the drop order, each step named, the specs kept.
    #[test]
    fn n7_cap_drops_paths_then_seals_then_titles() {
        let long = "t".repeat(300);
        let mut seals = Map::new();
        let mut paths = Map::new();
        for i in 0..1500 {
            let id = format!("{:064}", i % 200);
            seals.insert(id.clone(), json!({"spec": "s", "agent": "a"}));
            paths.insert(format!("dir/file-{i:05}.txt"), json!([id]));
        }
        let mut n = json!({"specs": [{"id": "s", "title": long, "agents": ["a"]}],
            "seals": seals, "paths": paths, "exit": 0});
        let out = capped(&mut n);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(out.len() <= NOTE_CAP, "{}", out.len());
        assert_eq!(v["truncated"], json!(["paths"]));
        assert_eq!(v["paths"]["dir/file-00000.txt"], 1);
        assert_eq!(v["seals"].as_object().map(|m| m.len()), Some(200));
        // Small enough: nothing dropped, no `truncated` key.
        let mut small = json!({"specs": [], "exit": 0, "truncated": []});
        let out = capped(&mut small);
        assert!(out.contains("\"truncated\":[]"), "{out}");
        // Huge: every step, titles cut, specs intact.
        let mut specs = Vec::new();
        for i in 0..400 {
            specs.push(json!({"id": format!("spec-{i}"), "title": long, "agents": ["a"]}));
        }
        let mut seals = Map::new();
        for i in 0..2000 {
            seals.insert(format!("{i:064}"), json!({"spec": "s", "agent": "a"}));
        }
        let mut n = json!({"specs": specs, "seals": seals, "paths": {}, "exit": 0});
        let out = capped(&mut n);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["truncated"], json!(["paths", "seals", "titles"]));
        assert!(v.get("seals").is_none());
        assert_eq!(v["specs"].as_array().map(Vec::len), Some(400));
        assert_eq!(
            v["specs"][0]["title"].as_str().map(|t| t.chars().count()),
            Some(TITLE_CAP)
        );
    }
}
