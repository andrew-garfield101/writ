//! Reading `.writ/hooks.log` for a hook killed before it finished (ruling
//! 213, reported by `writ doctor` in 0.4.6).
//!
//! Every hook firing from 0.4.5 on writes a `start` record before any work
//! and an `end` record as its last act, each carrying the process `pid`.
//! The rule is the stranger kit's (`hook_firings` in
//! `tools/stranger_kit/stranger.py`): walking the log in order, a firing
//! runs from its start to the next start with the same pid (pids are
//! reused); a firing with no `end` was killed, whatever it logged first. A
//! log with starts but no end record at all cannot tell (a build between
//! the two records) and reports nothing. One rule on top of the kit's,
//! because doctor runs while hooks do: a pid's last firing with no end whose
//! pid is still alive is running, not killed.
//!
//! Read only. Only `start` and `end` lines (and the records of a killed
//! firing) are parsed, so the cost is one read of the file.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::auto_seal::HOOKS_LOG;

/// One firing that started and never wrote its `end` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KilledFiring {
    /// Hook event (`PostToolUse`, `Stop`, ...).
    pub event: String,
    /// Host tool name, when the event has one.
    pub tool: Option<String>,
    /// The writ identity a later record of the firing resolved, else the
    /// host's `agent_type`, else its `agent_id`, else `session <id>`.
    pub identity: String,
    /// True when `identity` is a writ identity (a resolved `agent`, or the
    /// host's `agent_type`, which names a named subagent); false for the
    /// raw `agent_id` or session fallbacks, which `--agent` cannot take.
    pub identity_is_writ: bool,
    /// The start record's timestamp, as written.
    pub ts: String,
    pub pid: u64,
    /// The outcome of the last record the firing wrote (`start` when it
    /// wrote nothing after it).
    pub last_outcome: String,
    /// Paths named by the firing's records, in order, without repeats.
    pub paths: Vec<String>,
}

/// Killed firings in `.writ/hooks.log` that started after `after`.
/// `None` when the log cannot tell (no log, or starts with no end record).
pub fn killed_firings_in(
    writ_dir: &Path,
    after: Option<DateTime<Utc>>,
    alive: impl Fn(u32) -> bool,
) -> Option<Vec<KilledFiring>> {
    let text = std::fs::read_to_string(writ_dir.join(HOOKS_LOG)).ok()?;
    killed_firings(&text, after, alive)
}

/// [`killed_firings_in`] over the log's text. Two passes: the first parses
/// only `start` and `end` lines to find the firings with no end; the second
/// parses only the lines of those firings (rare), for their identity,
/// last outcome and paths.
pub fn killed_firings(
    text: &str,
    after: Option<DateTime<Utc>>,
    alive: impl Fn(u32) -> bool,
) -> Option<Vec<KilledFiring>> {
    let lines: Vec<&str> = text.lines().collect();
    // Each firing: (pid, start line, line of the pid's next start or EOF, ended).
    let mut firings: Vec<(u64, usize, usize, bool)> = Vec::new();
    let mut open_by_pid: std::collections::HashMap<u64, usize> = Default::default();
    let mut ends = 0usize;
    for (n, line) in lines.iter().enumerate() {
        let is_start = line.contains(r#""outcome":"start""#);
        if !is_start && !line.contains(r#""outcome":"end""#) {
            continue;
        }
        let Some(pid) = record_pid(line) else {
            continue;
        };
        if is_start {
            if let Some(prev) = open_by_pid.insert(pid, firings.len()) {
                firings[prev].2 = n;
            }
            firings.push((pid, n, lines.len(), false));
        } else {
            ends += 1;
            if let Some(i) = open_by_pid.remove(&pid) {
                firings[i].3 = true;
            }
        }
    }
    if ends == 0 {
        return None;
    }
    let out = firings
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.3)
        // CC's rule over the kit's: a pid's open last firing with a live
        // pid is a hook still running.
        .filter(|(i, f)| {
            !(open_by_pid.get(&f.0) == Some(i) && u32::try_from(f.0).is_ok_and(&alive))
        })
        .filter_map(|(_, &(pid, from, to, _))| {
            let recs: Vec<Value> = lines[from..to]
                .iter()
                .filter(|l| l.contains(r#""pid":"#))
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|r| r.get("pid").and_then(Value::as_u64) == Some(pid))
                .collect();
            describe(&recs)
        })
        .filter(|k| after.is_none_or(|a| parse_ts(&k.ts).is_none_or(|t| t > a)))
        .collect();
    Some(out)
}

/// The `pid` of one record line, parsed only when the line is a record.
fn record_pid(line: &str) -> Option<u64> {
    serde_json::from_str::<Value>(line)
        .ok()?
        .get("pid")
        .and_then(Value::as_u64)
}

fn parse_ts(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn describe(recs: &[Value]) -> Option<KilledFiring> {
    let first = recs.first()?;
    let s = |r: &Value, k: &str| {
        r.get(k)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let writ_identity = recs
        .iter()
        .find_map(|r| s(r, "agent"))
        .or_else(|| s(first, "agent_type"));
    let identity_is_writ = writ_identity.is_some();
    let identity = writ_identity
        .or_else(|| s(first, "agent_id"))
        .or_else(|| s(first, "session").map(|v| format!("session {v}")))
        .unwrap_or_else(|| "an unnamed session".to_string());
    let mut paths: Vec<String> = Vec::new();
    for r in recs {
        if let Some(p) = s(r, "path") {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }
    Some(KilledFiring {
        event: s(first, "event").unwrap_or_else(|| "unknown event".to_string()),
        tool: s(first, "tool").or_else(|| recs.iter().find_map(|r| s(r, "tool"))),
        identity,
        identity_is_writ,
        ts: s(first, "ts").unwrap_or_default(),
        pid: first.get("pid").and_then(Value::as_u64).unwrap_or_default(),
        last_outcome: recs
            .last()
            .and_then(|r| s(r, "outcome"))
            .unwrap_or_else(|| "start".to_string()),
        paths,
    })
}

// ---------------------------------------------------------------------------
// Store refusals (finding 314, 0.4.8)
// ---------------------------------------------------------------------------

/// One hook firing whose writ could not read the store: an `error` record
/// whose detail is a schema refusal (any release's wording, see
/// [`crate::migrate::is_schema_refusal`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRefusal {
    /// The record's timestamp, as written.
    pub ts: String,
    /// The store's schema the refusal names.
    pub schema: Option<u32>,
    /// The hook's writ version: the record's `writ` (0.4.8 on), else the
    /// version the refusal text names.
    pub version: Option<String>,
    /// The hook's binary (0.4.8 records carry it).
    pub writ_path: Option<String>,
    /// The edit the firing was for (0.4.8 records carry it).
    pub path: Option<String>,
}

/// Store refusals in `.writ/hooks.log` recorded after `after`, oldest
/// first. Read only; only lines naming a schema refusal are parsed.
pub fn store_refusals_in(writ_dir: &Path, after: Option<DateTime<Utc>>) -> Vec<StoreRefusal> {
    let Ok(text) = std::fs::read_to_string(writ_dir.join(HOOKS_LOG)) else {
        return Vec::new();
    };
    store_refusals(&text, after)
}

/// [`store_refusals_in`] over the log's text.
pub fn store_refusals(text: &str, after: Option<DateTime<Utc>>) -> Vec<StoreRefusal> {
    let s = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).map(str::to_string);
    text.lines()
        .filter(|l| l.contains(crate::migrate::SCHEMA_REFUSAL_PREFIX))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| r.get("outcome").and_then(Value::as_str) == Some("error"))
        .filter_map(|r| {
            let detail = s(&r, "detail")?;
            if !crate::migrate::is_schema_refusal(&detail) {
                return None;
            }
            let ts = s(&r, "ts").unwrap_or_default();
            if after.is_some_and(|a| parse_ts(&ts).is_none_or(|t| t <= a)) {
                return None;
            }
            Some(StoreRefusal {
                schema: number_after(&detail, crate::migrate::SCHEMA_REFUSAL_PREFIX)
                    .and_then(|n| n.parse().ok()),
                version: s(&r, "writ").or_else(|| number_after(&detail, "this binary is writ ")),
                writ_path: s(&r, "writ_path"),
                path: s(&r, "path"),
                ts,
            })
        })
        .collect()
}

/// The version-like token right after `marker` in `text` (`4`, `0.4.7`).
fn number_after(text: &str, marker: &str) -> Option<String> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let v: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let v = v.trim_end_matches('.').to_string();
    (!v.is_empty()).then_some(v)
}

// ---------------------------------------------------------------------------
// Refusals (finding 241, 0.4.7)
// ---------------------------------------------------------------------------

/// One recorded refusal of a seal over sealed lines, for one path: a hook
/// `refused` record in hooks.log, or a `seal_refused` event (reason
/// `survival_check`) in `security/events.jsonl` (hand seals write only the
/// event; the hook writes both for a foreign-line refusal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub path: String,
    /// The identity whose seal was refused.
    pub agent: String,
    /// The spec the refused seal was for, when recorded.
    pub spec: Option<String>,
    pub ts: DateTime<Utc>,
    /// The refusal's own text (what it drops, and its fix line).
    pub detail: String,
    /// Every path the same refusal named.
    pub paths: Vec<String>,
    /// True for a hooks.log record, false for a `seal_refused` event.
    pub from_hook: bool,
}

impl Refusal {
    /// The pasteable line after the refusal's last "fix: ", when it is a
    /// complete `writ seal` command (an own-line refusal prints
    /// `<same arguments>` instead, which is not).
    pub fn fix_line(&self) -> Option<String> {
        let first = self.detail.lines().next().unwrap_or_default();
        let (_, fix) = first.rsplit_once("fix: ")?;
        let fix = fix.trim();
        (fix.starts_with("writ seal ") && !fix.contains('<')).then(|| fix.to_string())
    }

    /// True for a refusal of the writer's own spec's earlier lines
    /// (finding 102), whose recorded text prints `<same arguments>`.
    pub fn is_own_lines(&self) -> bool {
        self.detail.starts_with("seal refused: ")
    }

    /// What the refused seal would have dropped, in the refusal's words:
    /// its first line, without the "writ did not seal P: " lead and
    /// without the choices and the fix that follow.
    pub fn what(&self) -> String {
        let mut s = self.detail.lines().next().unwrap_or_default().trim();
        for lead in ["seal refused: "] {
            s = s.strip_prefix(lead).unwrap_or(s);
        }
        if let Some((head, rest)) = s.split_once(": ") {
            if head.starts_with("writ did not seal ") {
                s = rest.strip_prefix("it drops ").unwrap_or(rest);
            }
        }
        for stop in [
            ". Merge their lines",
            " are no longer in",
            ". Nothing was sealed",
            "; fix: ",
        ] {
            if let Some(i) = s.find(stop) {
                s = &s[..i];
            }
        }
        s.trim_end_matches('.').to_string()
    }
}

/// Where `seal_refused` events are written, under `.writ/`.
pub const EVENTS_LOG: &str = "security/events.jsonl";

/// Every refusal over sealed lines recorded in hooks.log and
/// security/events.jsonl, in file order (hooks.log first). Read only;
/// a missing file reads as empty and an unparseable line is skipped (a
/// record writ cannot read is not a refusal it can name).
pub fn refusals_in(writ_dir: &Path) -> Vec<Refusal> {
    let read = |rel: &str| std::fs::read_to_string(writ_dir.join(rel)).unwrap_or_default();
    let hooks = read(HOOKS_LOG);
    let events = read(EVENTS_LOG);
    hook_refusals(&hooks)
        .chain(event_refusals(&events))
        .collect()
}

/// The newest refusal per path among `refusals`, for `wanted` paths only.
/// The hook writes a hooks.log record and an event for one foreign-line
/// refusal, the event a moment later and without the `--agent` a named
/// subagent's fix line carries, so an event within a second of a hook
/// record of the same identity is the same refusal and the record is kept.
pub fn latest_per_path(
    refusals: &[Refusal],
    wanted: &std::collections::HashSet<&str>,
) -> std::collections::BTreeMap<String, Refusal> {
    let mut out: std::collections::BTreeMap<String, Refusal> = Default::default();
    for r in refusals.iter().filter(|r| wanted.contains(r.path.as_str())) {
        let same_refusal = |have: &Refusal| {
            have.from_hook
                && !r.from_hook
                && have.agent == r.agent
                && (r.ts - have.ts).num_milliseconds().abs() < 1000
        };
        if out
            .get(&r.path)
            .is_none_or(|have| r.ts > have.ts && !same_refusal(have))
        {
            out.insert(r.path.clone(), r.clone());
        }
    }
    out
}

fn str_of(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `"outcome":"refused"` records of hooks.log, one per line (one path each).
fn hook_refusals(text: &str) -> impl Iterator<Item = Refusal> + '_ {
    text.lines()
        .filter(|l| l.contains(r#""outcome":"refused""#))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            let path = str_of(&v, "path")?;
            Some(Refusal {
                agent: str_of(&v, "agent")?,
                spec: str_of(&v, "spec"),
                ts: parse_ts(&str_of(&v, "ts")?)?,
                detail: str_of(&v, "detail").unwrap_or_default(),
                paths: vec![path.clone()],
                from_hook: true,
                path,
            })
        })
}

/// `seal_refused` events with reason `survival_check`, one per file named.
fn event_refusals(text: &str) -> impl Iterator<Item = Refusal> + '_ {
    text.lines()
        .filter(|l| l.contains(r#""seal_refused""#) && l.contains(r#""survival_check""#))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v.get("event_type").and_then(Value::as_str) == Some("seal_refused"))
        .flat_map(|v| {
            let files: Vec<String> = v
                .get("files")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let agent = str_of(&v, "agent_id");
            let ts = str_of(&v, "timestamp").and_then(|t| parse_ts(&t));
            let spec = v
                .get("specs")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .map(str::to_string);
            let detail = str_of(&v, "details").unwrap_or_default();
            files
                .iter()
                .filter_map(|path| {
                    Some(Refusal {
                        path: path.clone(),
                        agent: agent.clone()?,
                        spec: spec.clone(),
                        ts: ts?,
                        detail: detail.clone(),
                        paths: files.clone(),
                        from_hook: false,
                    })
                })
                .collect::<Vec<_>>()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(pid: u32, ts: &str) -> String {
        format!(
            r#"{{"event":"PostToolUse","outcome":"start","agent_type":"amis","tool":"Edit","ts":"{ts}","pid":{pid}}}"#
        )
    }
    fn end(pid: u32) -> String {
        format!(
            r#"{{"event":"PostToolUse","outcome":"end","ts":"2026-11-23T10:00:09Z","pid":{pid}}}"#
        )
    }

    #[test]
    fn f213_kit_rule_start_without_end_before_the_next_start_is_killed() {
        let log = [
            start(7, "2026-11-23T10:00:00Z"),
            r#"{"event":"PostToolUse","outcome":"attributed","path":"a.rs","agent":"amis-x","pid":7}"#
                .to_string(),
            start(7, "2026-11-23T10:00:05Z"),
            end(7),
            start(8, "2026-11-23T10:00:06Z"),
            end(8),
        ]
        .join("\n");
        let k = killed_firings(&log, None, |_| false).unwrap();
        assert_eq!(k.len(), 1, "{k:?}");
        assert_eq!(k[0].identity, "amis-x");
        assert_eq!(k[0].last_outcome, "attributed");
        assert_eq!(k[0].paths, vec!["a.rs".to_string()]);
        assert_eq!(k[0].ts, "2026-11-23T10:00:00Z");
    }

    #[test]
    fn f213_open_last_firing_is_killed_when_dead_and_running_when_alive() {
        let log = [end(1), start(9, "2026-11-23T10:00:00Z")].join("\n");
        assert_eq!(killed_firings(&log, None, |_| false).unwrap().len(), 1);
        assert!(killed_firings(&log, None, |p| p == 9).unwrap().is_empty());
        // An earlier open firing of a live pid was closed by its next start:
        // killed whatever the pid is doing now.
        let log = [
            start(9, "2026-11-23T10:00:00Z"),
            end(9).replace("9}", "3}"),
            start(9, "2026-11-23T10:00:05Z"),
        ]
        .join("\n");
        assert_eq!(killed_firings(&log, None, |p| p == 9).unwrap().len(), 1);
    }

    #[test]
    fn f213_no_end_record_cannot_tell() {
        let log = [start(1, "2026-11-23T10:00:00Z")].join("\n");
        assert!(killed_firings(&log, None, |_| false).is_none());
        assert!(killed_firings("", None, |_| false).is_none());
    }

    #[test]
    fn f213_after_drops_older_firings() {
        let log = [
            start(1, "2026-11-23T09:00:00Z"),
            start(1, "2026-11-23T11:00:00Z"),
            end(1),
        ]
        .join("\n");
        let after = parse_ts("2026-11-23T10:00:00Z");
        assert!(killed_firings(&log, after, |_| false).unwrap().is_empty());
        assert_eq!(killed_firings(&log, None, |_| false).unwrap().len(), 1);
    }

    const FOREIGN: &str = "writ did not seal app.py: it drops 12 line(s) of app.py that agent bravo sealed (spec sb, seal b48ad1c7a0e9). Merge their lines back and seal again, or keep your version and record the removal on purpose; to get their version back: writ restore b48ad1c7a0e9 --paths app.py; fix: writ seal --paths app.py --auto --allow-removals app.py";

    fn hook_refused(agent: &str, ts: &str, detail: &str) -> String {
        json_line(
            &serde_json::json!({"event": "PostToolUse", "tool": "Write", "path": "app.py",
            "agent": agent, "spec": "sa", "outcome": "refused", "told": true,
            "detail": detail, "ts": ts, "pid": 7}),
        )
    }

    fn event_refused(agent: &str, ts: &str, reason: &str) -> String {
        json_line(&serde_json::json!({"timestamp": ts, "severity": "warning",
            "event_type": "seal_refused", "agent_id": agent, "details": FOREIGN,
            "reason": reason, "specs": ["sa"], "files": ["app.py", "b.py"], "lines": 12}))
    }

    fn json_line(v: &Value) -> String {
        v.to_string()
    }

    #[test]
    fn f241_refusal_what_and_fix_line_come_from_the_refusal_text() {
        let r = hook_refusals(&hook_refused("alpha", "2026-11-29T10:00:00.100Z", FOREIGN))
            .next()
            .unwrap();
        assert_eq!(
            r.what(),
            "12 line(s) of app.py that agent bravo sealed (spec sb, seal b48ad1c7a0e9)"
        );
        assert_eq!(
            r.fix_line().as_deref(),
            Some("writ seal --paths app.py --auto --allow-removals app.py")
        );
        // An own-line refusal prints `<same arguments>`: no pasteable line.
        let own = "seal refused: 3 line(s) that spec 'sa' sealed are no longer in app.py on disk. \
                   No other agent has worked on app.py since your last seal of it. Nothing was sealed.\n  \
                   app.py: line(s) 4-6\nChoose one:\n  remove them on purpose: writ seal <same arguments> --allow-removals app.py";
        let r = hook_refusals(&hook_refused("alpha", "2026-11-29T10:00:00Z", own))
            .next()
            .unwrap();
        assert_eq!(r.what(), "3 line(s) that spec 'sa' sealed");
        assert_eq!(r.fix_line(), None);
    }

    #[test]
    fn f241_events_count_only_survival_refusals_one_per_file() {
        let text = [
            event_refused("alpha", "2026-11-29T10:00:00Z", "survival_check"),
            event_refused("alpha", "2026-11-29T10:00:01Z", "scope_violation"),
        ]
        .join("\n");
        let rs: Vec<Refusal> = event_refusals(&text).collect();
        assert_eq!(rs.len(), 2, "{rs:?}");
        assert!(rs.iter().all(|r| r.paths.len() == 2 && !r.from_hook));
    }

    #[test]
    fn f241_latest_per_path_keeps_the_hook_record_over_its_own_event() {
        let hooks = hook_refused("alpha", "2026-11-29T10:00:00.100Z", FOREIGN);
        let events = event_refused("alpha", "2026-11-29T10:00:00.100421Z", "survival_check");
        let all: Vec<Refusal> = hook_refusals(&hooks)
            .chain(event_refusals(&events))
            .collect();
        let wanted: std::collections::HashSet<&str> = ["app.py"].into_iter().collect();
        let latest = latest_per_path(&all, &wanted);
        assert_eq!(latest.len(), 1);
        assert!(latest["app.py"].from_hook, "the hook record is kept");
        // A later refusal by someone else replaces it.
        let later = event_refused("human", "2026-11-29T10:05:00Z", "survival_check");
        let all: Vec<Refusal> = all.into_iter().chain(event_refusals(&later)).collect();
        assert_eq!(latest_per_path(&all, &wanted)["app.py"].agent, "human");
    }
}

#[cfg(test)]
mod store_refusal_314_tests {
    use super::*;

    /// Bri's probe record (evidence/0.4.8-schema-skew/output.txt).
    const PROBE: &str = r#"{"event":"PostToolUse","outcome":"start","session":"5","tool":"Edit","ts":"2026-12-28T16:36:08.402Z","ms":0,"pid":36197}
{"event":"PostToolUse","outcome":"error","detail":"this repository uses writ schema v4; upgrade to a writ release supporting schema v4 or newer (this binary is writ 0.4.7 and supports up to v3)","ts":"2026-12-28T16:36:08.402Z","ms":0,"pid":36197}
{"event":"PostToolUse","outcome":"end","ts":"2026-12-28T16:36:08.402Z","ms":0,"pid":36197}
"#;

    #[test]
    fn f314_reads_a_0_4_7_schema_refusal() {
        let r = store_refusals(PROBE, None);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].schema, Some(4));
        assert_eq!(r[0].version.as_deref(), Some("0.4.7"));
        assert_eq!(r[0].writ_path, None);
        assert_eq!(r[0].ts, "2026-12-28T16:36:08.402Z");
    }

    #[test]
    fn f314_a_refusal_before_the_last_seal_is_history() {
        let after = parse_ts("2026-12-28T16:36:09Z");
        assert!(store_refusals(PROBE, after).is_empty());
        let before = parse_ts("2026-12-28T16:36:07Z");
        assert_eq!(store_refusals(PROBE, before).len(), 1);
    }
}
