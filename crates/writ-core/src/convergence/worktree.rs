//! Sprint 12 item 2, slice 1: fold one git worktree's sealed work onto main.
//!
//! The fold runs at `writ finish` in the main checkout. Per worktree:
//! base = the merge base of main's HEAD and the commit recorded on the
//! worktree's last seal ([`fold_base_commit`]); left = what main would
//! commit for a path; right = the worktree specs' last sealed version of
//! that path. Only paths the worktree sealed take part, so a worktree on a
//! stale base never reverts main's later work on files it did not touch.
//!
//! Finish never picks a side: a path that does not merge cleanly, or a
//! merge that would drop a line a side sealed, skips the whole worktree
//! with one line naming the paths ([`Skip::line`]). So do unsealed changes
//! in the worktree, an unreadable base, and a live claim on the worktree's
//! specs ([`skip_before_fold`]). A fold that would change nothing is
//! [`FoldOutcome::Unchanged`], so finish can run twice.
//!
//! This module works on plain inputs; the repository glue gathers them.

use std::collections::{BTreeMap, HashMap};

use super::survival::{merge_losses_informed, SurvivalLoss};
use super::{three_way_merge, FileMergeResult};

/// One path in a fold: its content at the base commit, on main, and as the
/// worktree sealed it. `None` is "absent" (not in the tree, or deleted).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldPath {
    pub base: Option<String>,
    pub left: Option<String>,
    pub right: Option<String>,
}

/// Everything one fold needs, for one worktree.
#[derive(Debug, Clone, Default)]
pub struct FoldInput {
    /// The worktree, as its skip line names it (git's worktree id).
    pub worktree: String,
    /// Main's HEAD seal and the worktree's newest seal, for the skip line.
    pub left_seal: Option<String>,
    pub right_seal: Option<String>,
    /// The paths the worktree's specs sealed.
    pub paths: BTreeMap<String, FoldPath>,
    /// Survival sides per path: (spec id or "main", that side's version).
    /// Each side's additions relative to the base must be in the result.
    pub sides: BTreeMap<String, Vec<(String, String)>>,
    /// Per path, per spec: lines a seal removed while its recorded base
    /// held them (never a converge seal), which the merge may drop.
    pub excused: BTreeMap<String, HashMap<String, HashMap<String, usize>>>,
    /// Slice 3: resolve regions of the one class ([`resolve_both_inserted`])
    /// instead of skipping (`[worktree] resolve`, default true in finish).
    pub resolve: bool,
    /// Per path: main's lines go first in a resolved region (main's change
    /// is the older seal). A missing path reads as true.
    pub left_first: BTreeMap<String, bool>,
    /// Per path: (main's seal that last changed it, the worktree's seal
    /// that last recorded it), for the resolution note.
    pub path_seals: BTreeMap<String, (Option<String>, Option<String>)>,
}

/// Slice 3: one region where main and the worktree both inserted different
/// lines at the same point, resolved by keeping both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldResolution {
    pub path: String,
    /// The base line both insertions follow (1-based; 0 is the top of the
    /// file).
    pub after_line: usize,
    /// Main's lines first (main's change is the older seal).
    pub left_first: bool,
    pub left_seal: Option<String>,
    pub right_seal: Option<String>,
    /// Finding 325's class: the worktree's region holds main's region in
    /// order, and the base lines (1-based, inclusive) it replaced. `None`
    /// for the both-inserted class.
    pub contains_main: Option<(usize, usize)>,
}

/// The first class finish resolves (0.4.8, slice 3).
pub const RESOLVE_CLASS: &str = "both-inserted";
/// The second class (finding 325): the worktree's region contains main's
/// region, in order, so taking the worktree's lines keeps every line.
pub const CONTAINS_CLASS: &str = "worktree-contains-main";
/// How it resolves it.
pub const CONTAINS_METHOD: &str = "the worktree's lines kept, which hold main's in order";
/// How it resolves it.
pub const RESOLVE_METHOD: &str = "both kept, in seal order";
/// Its confidence, and the least a resolution needs (as designed).
pub const RESOLVE_CONFIDENCE: f64 = 0.9;
pub const RESOLVE_THRESHOLD: f64 = 0.85;

impl FoldResolution {
    /// "a.txt after line 5: both kept, main's lines first (main seal X,
    /// wt-x seal Y)".
    pub fn note(&self, worktree: &str) -> String {
        let first = if self.left_first {
            "main's lines first".to_string()
        } else {
            format!("{worktree}'s lines first")
        };
        let mut seals: Vec<String> = Vec::new();
        if let Some(s) = &self.left_seal {
            seals.push(format!("main seal {}", short12(s)));
        }
        if let Some(s) = &self.right_seal {
            seals.push(format!("{worktree} seal {}", short12(s)));
        }
        let seals = if seals.is_empty() {
            String::new()
        } else {
            format!(" ({})", seals.join(", "))
        };
        if let Some((a, b)) = self.contains_main {
            return format!(
                "{} {}: {worktree}'s lines kept, they hold main's{seals}",
                self.path,
                lines_label(a, b)
            );
        }
        let at = match self.after_line {
            0 => "at the top".to_string(),
            n => format!("after line {n}"),
        };
        format!("{} {at}: both kept, {first}{seals}", self.path)
    }

    /// A record read back from a converge seal (a finish that failed after
    /// folding, finding 299); `None` for a record of another shape.
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let contains_main = if s("class").as_deref() == Some(CONTAINS_CLASS) {
            let l = v.get("lines")?.as_array()?;
            Some((l.first()?.as_u64()? as usize, l.get(1)?.as_u64()? as usize))
        } else {
            None
        };
        Some(Self {
            path: s("path")?,
            after_line: v.get("after_line")?.as_u64()? as usize,
            left_first: v.get("left_first")?.as_bool()?,
            left_seal: s("left_seal"),
            right_seal: s("right_seal"),
            contains_main,
        })
    }

    /// The record in the converge seal's signed `converged_from.resolutions`.
    pub fn to_json(&self) -> serde_json::Value {
        if let Some((a, b)) = self.contains_main {
            return serde_json::json!({
                "path": self.path,
                "after_line": self.after_line,
                "lines": [a, b],
                "class": CONTAINS_CLASS,
                "method": CONTAINS_METHOD,
                "confidence": RESOLVE_CONFIDENCE,
                "left_first": self.left_first,
                "left_seal": self.left_seal,
                "right_seal": self.right_seal,
            });
        }
        serde_json::json!({
            "path": self.path,
            "after_line": self.after_line,
            "class": RESOLVE_CLASS,
            "method": RESOLVE_METHOD,
            "confidence": RESOLVE_CONFIDENCE,
            "left_first": self.left_first,
            "left_seal": self.left_seal,
            "right_seal": self.right_seal,
        })
    }
}

/// Why a worktree was not folded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The worktree and main changed the same lines: per path, the base
    /// line ranges (1-based, inclusive) of the conflicting regions.
    Conflict {
        regions: Vec<(String, usize, usize)>,
    },
    /// The clean merge would drop lines a side sealed.
    WouldLoseLines,
    /// The worktree holds changes no seal recorded.
    Unsealed,
    /// The worktree's recorded path exists but is no longer a git worktree
    /// of this repository (moved, or replaced by another checkout), so its
    /// files cannot be trusted for the unsealed check. A missing path is a
    /// note, not a skip ([`WorktreeFoldPlan::path_gone`]).
    NotThisWorktree { path: String },
    /// The base commit cannot be read (the commit on the worktree's last
    /// seal is gone from git, or there is no git).
    NoBase,
    /// A spec of the worktree is claimed by a live holder (finding 275's
    /// rule: its recorded pid is running).
    LiveClaim { spec: String, holder: String },
    /// Slice 3: hooks.log shows an agent still running in the worktree (a
    /// tool record there with no Stop, SubagentStop or SessionEnd after it,
    /// inside the stale bound).
    LiveAgent { agent: String },
}

/// A worktree left out of this finish, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    pub worktree: String,
    pub reason: SkipReason,
    /// The paths the reason is about.
    pub paths: Vec<String>,
    /// For [`SkipReason::WouldLoseLines`]: what would be lost.
    pub losses: Vec<SurvivalLoss>,
    /// Main's HEAD seal and the worktree's newest seal (conflict line).
    pub left_seal: Option<String>,
    pub right_seal: Option<String>,
    /// The worktree's directory as the user sees it from the main checkout
    /// (`../wt-x`, `.claude/worktrees/cc`), when known.
    pub dir: Option<String>,
    /// Finding 325, for a conflict: per conflicting path, the worktree spec
    /// whose seal last recorded it, so the line can name the seal command.
    pub specs: Vec<(String, String)>,
}

/// "line 5" or "lines 5 to 7".
fn lines_label(a: usize, b: usize) -> String {
    if a == b {
        format!("line {a}")
    } else {
        format!("lines {a} to {b}")
    }
}

fn short12(id: &str) -> &str {
    &id[..12.min(id.len())]
}

impl Skip {
    /// "worktree <id> (<dir>)".
    pub fn label(&self) -> String {
        match &self.dir {
            Some(d) => format!("worktree {} ({d})", self.worktree),
            None => format!("worktree {}", self.worktree),
        }
    }

    /// The one line finish prints for this worktree (wording agreed with the
    /// CLI assertions' owner; rulings of 2026-12-28 on the 0.4.8 fold review).
    pub fn line(&self) -> String {
        let who = self.label();
        let id = &self.worktree;
        let paths = self.paths.join(", ");
        let at_dir = self.dir.as_deref().unwrap_or(id.as_str());
        match &self.reason {
            SkipReason::Conflict { regions } => {
                let main = match &self.left_seal {
                    Some(s) => format!("main (seal {})", short12(s)),
                    None => "main".to_string(),
                };
                let here = match &self.right_seal {
                    Some(s) => format!("{id} (seal {})", short12(s)),
                    None => id.to_string(),
                };
                let at: Vec<String> = regions
                    .iter()
                    .map(|(p, a, b)| format!("{p} {}", lines_label(*a, *b)))
                    .collect();
                // Finding 325: name the seal command and the spec, since the
                // worktree's spec is usually done and a plain seal there
                // would belong to no spec, which the fold does not take.
                let mut by_spec: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
                for (p, s) in &self.specs {
                    let v = by_spec.entry(s.as_str()).or_default();
                    if !v.contains(&p.as_str()) {
                        v.push(p.as_str());
                    }
                }
                let how = if by_spec.is_empty() {
                    "seal it".to_string()
                } else {
                    let cmds: Vec<String> = by_spec
                        .iter()
                        .map(|(s, ps)| format!("`writ seal --spec {s} --paths {}`", ps.join(",")))
                        .collect();
                    format!("seal it with {}", cmds.join(" and "))
                };
                format!(
                    "{who} not converged: changed in {main} and in {here}: {}; in {at_dir}, take main's {} into your copy and {how}, then finish again",
                    at.join(", "),
                    at.join(" and ")
                )
            }
            SkipReason::WouldLoseLines => {
                let n: usize = self.losses.iter().map(|l| l.lines.len()).sum();
                format!(
                    "{who} not converged: merging it would drop {n} sealed line(s) in {paths}; nothing was written"
                )
            }
            SkipReason::Unsealed => {
                format!("{who} has unsealed changes: {paths}; seal them, then finish again")
            }
            SkipReason::NotThisWorktree { path } => format!(
                "{who} not converged: its path {path} is no longer a git worktree of this checkout; seal its work there, then finish again"
            ),
            SkipReason::NoBase => format!(
                "{who} not converged: the commit its last seal recorded is no longer in git, so there is no base to merge from"
            ),
            SkipReason::LiveClaim { spec, holder } => format!(
                "{who} is live: spec '{spec}' is claimed by '{holder}', which is still running; finish again after it stops"
            ),
            SkipReason::LiveAgent { agent } => format!(
                "{who} is live: agent {agent} is still running; finish again after it stops"
            ),
        }
    }

    /// The reason in a few words, for the receipt's "Not converged" entry
    /// and finish's left out list.
    pub fn word(&self) -> &'static str {
        match self.reason {
            SkipReason::Conflict { .. } => "conflict",
            SkipReason::WouldLoseLines => "would lose lines",
            SkipReason::Unsealed => "unsealed changes",
            SkipReason::NotThisWorktree { .. } => "not a worktree of this checkout",
            SkipReason::NoBase => "no base",
            SkipReason::LiveClaim { .. } => "live claim",
            SkipReason::LiveAgent { .. } => "live agent",
        }
    }
}

/// The result of folding one worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FoldOutcome {
    /// Main already holds every path as the fold would leave it.
    Unchanged,
    /// The paths whose content changes, with the folded content (`None`:
    /// the path is deleted).
    Folded {
        files: BTreeMap<String, Option<String>>,
    },
    Skipped(Skip),
}

/// What the repository glue knows about a worktree before any merge.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreFold<'a> {
    /// The recorded path when it exists but is no longer a git worktree of
    /// this repository.
    pub not_this_worktree: Option<&'a str>,
    /// `(spec, holder)` when a spec of the worktree is claimed by a live
    /// holder.
    pub live_claim: Option<(&'a str, &'a str)>,
    /// An agent hooks.log shows still running in the worktree (slice 3).
    pub live_agent: Option<&'a str>,
    /// Paths in the worktree with changes no seal recorded.
    pub unsealed: &'a [String],
    /// The base commit can be read.
    pub base_readable: bool,
}

/// The skip reasons known before any merge (A9, A11), first match wins:
/// not a worktree of this repository, a live claim, unsealed changes, no
/// base. `None`: go ahead.
pub fn skip_before_fold(worktree: &str, facts: PreFold<'_>) -> Option<Skip> {
    let skip = |reason, paths: Vec<String>| Skip {
        worktree: worktree.to_string(),
        reason,
        paths,
        losses: Vec::new(),
        left_seal: None,
        right_seal: None,
        dir: None,
        specs: Vec::new(),
    };
    if let Some(path) = facts.not_this_worktree {
        return Some(skip(
            SkipReason::NotThisWorktree {
                path: path.to_string(),
            },
            Vec::new(),
        ));
    }
    if let Some(agent) = facts.live_agent {
        return Some(skip(
            SkipReason::LiveAgent {
                agent: agent.to_string(),
            },
            Vec::new(),
        ));
    }
    if let Some((spec, holder)) = facts.live_claim {
        return Some(skip(
            SkipReason::LiveClaim {
                spec: spec.to_string(),
                holder: holder.to_string(),
            },
            Vec::new(),
        ));
    }
    if !facts.unsealed.is_empty() {
        let mut p = facts.unsealed.to_vec();
        p.sort();
        return Some(skip(SkipReason::Unsealed, p));
    }
    if !facts.base_readable {
        return Some(skip(SkipReason::NoBase, Vec::new()));
    }
    None
}

/// One path's merge: `Ok(Some(c))` the folded content (`None` inside:
/// deleted), `Err(ranges)` a conflict with its base line ranges.
fn merge_path(p: &FoldPath) -> Result<Option<String>, Vec<(usize, usize)>> {
    let FoldPath { base, left, right } = p;
    if right == left || right == base {
        return Ok(left.clone());
    }
    if left == base {
        return Ok(right.clone());
    }
    let whole = || {
        let n = base.as_deref().map_or(0, |b| b.lines().count());
        vec![(1, n.max(1))]
    };
    // Both sides changed the path, differently.
    match (base, left, right) {
        // One side deleted the file, the other changed it.
        (Some(_), None, Some(_)) | (Some(_), Some(_), None) => Err(whole()),
        (b, Some(l), Some(r)) => match three_way_merge(b.as_deref().unwrap_or(""), l, r) {
            FileMergeResult::Clean(m) => Ok(Some(m)),
            FileMergeResult::Conflict(regions) => {
                let base_text = b.as_deref().unwrap_or("");
                let total = base_text.lines().count();
                Err(regions
                    .iter()
                    .map(|g| {
                        // Finding 316: a region past the base's last line with
                        // no base lines is the file's last lines, replaced
                        // differently on both sides (the merge sees both
                        // deleting them and appending): name those lines, not
                        // the line after the end.
                        if g.base_lines.is_empty() && g.base_start > total && total > 0 {
                            let k =
                                trailing_deleted(base_text, l).min(trailing_deleted(base_text, r));
                            if k > 0 {
                                return (total - k + 1, total);
                            }
                        }
                        let a = g.base_start.max(1);
                        (a, a + g.base_lines.len().max(1) - 1)
                    })
                    .collect())
            }
        },
        // Both absent cannot differ; base absent and one side absent was
        // handled by `left == base` or `right == base`.
        _ => Err(whole()),
    }
}

/// Slice 3: the agents `hooks.log` shows still running in checkout
/// `root`, from its lines (oldest first) as of `now`. Only records inside
/// the hook's stale bound count. Records are keyed by `agent_id`, else by
/// `session`; a key is live in `root` when its newest record naming `root`
/// is not followed by a Stop, SubagentStop or SessionEnd of the same key.
/// `None` when no record inside the bound names `root`: the log says
/// nothing, and the claim rule decides.
pub fn live_agents_in_log<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    root: &std::path::Path,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Vec<String>> {
    let cutoff = now - chrono::Duration::seconds(crate::auto_seal::WINDOW_STALE_SECS);
    let want = canonical(root);
    let mut seen_root = false;
    // key -> (label, active in root after the last end)
    let mut keys: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for line in lines {
        // Most lines are not start records, or are start records from the
        // main checkout that neither name a root nor end a key: skip them
        // without parsing (the bound holds about 1 MB on a busy repo).
        if !line.contains(r#""outcome":"start""#)
            || !(line.contains(r#""root":"#)
                || line.contains(r#"Stop""#)
                || line.contains(r#"essionEnd""#))
        {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v.get("outcome").and_then(|o| o.as_str()) != Some("start") {
            continue;
        }
        let Some(ts) = v
            .get("ts")
            .and_then(|t| t.as_str())
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        else {
            continue;
        };
        if ts.with_timezone(&chrono::Utc) < cutoff {
            continue;
        }
        let s = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_string)
        };
        let key = match (s("agent_id"), s("session")) {
            (Some(a), _) => format!("agent:{a}"),
            (None, Some(sess)) => format!("session:{sess}"),
            (None, None) => continue,
        };
        let event = s("event").unwrap_or_default();
        if matches!(
            event.as_str(),
            "Stop" | "SubagentStop" | "SessionEnd" | "sessionEnd"
        ) {
            if let Some(k) = keys.get_mut(&key) {
                k.1 = false;
            }
            continue;
        }
        let here = s("root").is_some_and(|r| canonical(std::path::Path::new(&r)) == want);
        if !here {
            continue;
        }
        seen_root = true;
        let label = match (s("agent_type"), s("agent_id"), s("session")) {
            (Some(ty), Some(id), _) => format!("{ty} ({id})"),
            (None, Some(id), _) => id,
            (_, None, Some(sess)) => format!("session {}", &sess[..sess.len().min(8)]),
            _ => key.clone(),
        };
        keys.insert(key, (label, true));
    }
    seen_root.then(|| {
        keys.into_values()
            .filter(|(_, live)| *live)
            .map(|(l, _)| l)
            .collect()
    })
}

fn canonical(p: &std::path::Path) -> std::path::PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Bytes read from the end of `hooks.log` per step when looking for live
/// agents; the read stops once a step starts before the stale bound.
const LIVE_TAIL_STEP: u64 = 256 * 1024;

/// [`live_agents_in_log`] over the store's `hooks.log`, reading backward
/// from its end only as far as the stale bound reaches.
pub fn live_agents(writ_dir: &std::path::Path, root: &std::path::Path) -> Option<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let now = chrono::Utc::now();
    let cutoff = now - chrono::Duration::seconds(crate::auto_seal::WINDOW_STALE_SECS);
    let mut f = std::fs::File::open(writ_dir.join(crate::auto_seal::HOOKS_LOG)).ok()?;
    let len = f.metadata().ok()?.len();
    let mut start = len;
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let from = start.saturating_sub(LIVE_TAIL_STEP);
        let mut chunk = vec![0u8; (start - from) as usize];
        f.seek(SeekFrom::Start(from)).ok()?;
        f.read_exact(&mut chunk).ok()?;
        chunk.extend_from_slice(&buf);
        buf = chunk;
        start = from;
        if start == 0 {
            break;
        }
        // The first whole line of what we hold: stop when it is older
        // than the bound (every record before it is older still).
        let first = buf
            .iter()
            .position(|b| *b == b'\n')
            .map(|i| &buf[i + 1..])
            .and_then(|rest| rest.split(|b| *b == b'\n').next())
            .and_then(|l| serde_json::from_slice::<serde_json::Value>(l).ok())
            .and_then(|v| {
                v.get("ts")
                    .and_then(|t| t.as_str())
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            });
        if first.is_some_and(|ts| ts.with_timezone(&chrono::Utc) < cutoff) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 {
        lines.next(); // a partial line
    }
    live_agents_in_log(lines, root, now)
}

/// Slice 3: resolve a conflicting path when every conflict region is the
/// one class: both sides inserted lines at the same point, the two
/// insertions share no line, neither is an import block, and (for lines
/// both appended at the end) both kept the base's last line, so it is not a
/// replacement in disguise. Both are kept, main's first when `left_first`.
/// `None`: some region is outside the class, so the worktree skips.
pub fn resolve_both_inserted(
    p: &FoldPath,
    left_first: bool,
) -> Option<(String, Vec<(usize, Option<(usize, usize)>)>)> {
    let (Some(l), Some(r)) = (&p.left, &p.right) else {
        return None;
    };
    let b = p.base.as_deref().unwrap_or("");
    let FileMergeResult::Conflict(regions) = three_way_merge(b, l, r) else {
        return None;
    };
    let base_lines: Vec<&str> = b.lines().collect();
    let total = base_lines.len();
    let kept_last = |side: &str, tail: &[String]| {
        let lines: Vec<&str> = side.lines().collect();
        lines.len() > tail.len()
            && lines[lines.len() - tail.len()..]
                .iter()
                .zip(tail)
                .all(|(a, b)| *a == b.as_str())
            && Some(&lines[lines.len() - tail.len() - 1]) == base_lines.last()
    };
    let mut res = Vec::new();
    let mut at = Vec::new();
    for g in &regions {
        let shared = g.left_lines.iter().any(|x| g.right_lines.contains(x));
        let in_class = g.base_lines.is_empty()
            && !g.left_lines.is_empty()
            && !g.right_lines.is_empty()
            && !shared
            && !super::is_import_region(&g.left_lines)
            && !super::is_import_region(&g.right_lines)
            && (g.base_start <= total
                || total == 0
                || (kept_last(l, &g.left_lines) && kept_last(r, &g.right_lines)));
        // The classes' confidence (0.9) clears the threshold (0.85); every
        // other class is out.
        if !in_class {
            // Finding 325: the worktree's region holds every line of main's,
            // in the same order (the shape "take main's line into your copy"
            // makes). Taking the worktree's lines keeps all of main's. An
            // empty main region is the class above, never this one.
            let holds_main = !g.left_lines.is_empty() && {
                let mut it = g.right_lines.iter();
                g.left_lines.iter().all(|x| it.any(|y| y == x))
            };
            if !holds_main {
                return None;
            }
            res.push(super::RegionResolution {
                lines: g.right_lines.clone(),
                class: super::ConflictClass::BothModified,
                method: CONTAINS_METHOD.to_string(),
                confidence: RESOLVE_CONFIDENCE,
            });
            let range = if !g.base_lines.is_empty() {
                let a = g.base_start.max(1);
                (a, a + g.base_lines.len() - 1)
            } else if g.base_start > total && total > 0 {
                // A replaced last line (finding 316's shape).
                let k = trailing_deleted(b, l).min(trailing_deleted(b, r)).max(1);
                (total - k + 1, total)
            } else {
                let a = g.base_start.max(1);
                (a, a)
            };
            at.push((g.base_start.saturating_sub(1), Some(range)));
            continue;
        }
        let (first, second) = if left_first {
            (&g.left_lines, &g.right_lines)
        } else {
            (&g.right_lines, &g.left_lines)
        };
        res.push(super::RegionResolution {
            lines: first.iter().chain(second.iter()).cloned().collect(),
            class: super::ConflictClass::BothInserted,
            method: RESOLVE_METHOD.to_string(),
            confidence: RESOLVE_CONFIDENCE,
        });
        at.push((g.base_start.saturating_sub(1), None));
    }
    // The fold's survival check then confirms both sides' lines are in it.
    let content = super::rebuild_with_resolutions(b, l, r, &regions, &res);
    Some((content, at))
}

/// Finding 326: whether the worktree's `path` holds exactly what main's
/// HEAD commit holds for it (both absent counts as equal). False when main
/// has no HEAD or its tree cannot be read.
#[cfg(feature = "bridge")]
fn equals_main_head(
    main_root: &std::path::Path,
    main_head: Option<&str>,
    wt_root: &std::path::Path,
    path: &str,
) -> bool {
    let Some(head) = main_head else {
        return false;
    };
    let Ok(g) = git2::Repository::discover(main_root) else {
        return false;
    };
    let Some(tree) = git2::Oid::from_str(head)
        .ok()
        .and_then(|o| g.find_commit(o).ok())
        .and_then(|c| c.tree().ok())
    else {
        return false;
    };
    let at_head = match tree.get_path(std::path::Path::new(path)) {
        Ok(entry) => match g.find_blob(entry.id()) {
            Ok(b) => Some(b.content().to_vec()),
            Err(_) => return false,
        },
        Err(_) => None,
    };
    let here = std::fs::read(wt_root.join(path)).ok();
    at_head == here
}

/// Finding 316: how many of `base`'s last lines `side` deleted (a run of
/// deleted base lines ending at the base's last line).
fn trailing_deleted(base: &str, side: &str) -> usize {
    let b: Vec<&str> = base.lines().collect();
    let s: Vec<&str> = side.lines().collect();
    let mut gone = vec![false; b.len()];
    for op in crate::diff::diff_ops(&b, &s) {
        if let crate::diff::EditOp::Delete(o) = op {
            gone[o] = true;
        }
    }
    gone.iter().rev().take_while(|g| **g).count()
}

/// Fold one worktree (slice 1: no region resolution, no escalation).
pub fn fold_worktree(input: &FoldInput) -> FoldOutcome {
    fold_worktree_with(input).0
}

/// [`fold_worktree`] and the regions it resolved (slice 3; empty unless
/// `input.resolve` and the outcome is [`FoldOutcome::Folded`]).
pub fn fold_worktree_with(input: &FoldInput) -> (FoldOutcome, Vec<FoldResolution>) {
    let mut files = BTreeMap::new();
    let mut conflicts = Vec::new();
    let mut resolved: Vec<FoldResolution> = Vec::new();
    for (path, p) in &input.paths {
        match merge_path(p) {
            Ok(m) => {
                if m != p.left {
                    files.insert(path.clone(), m);
                }
            }
            Err(ranges) => {
                let left_first = input.left_first.get(path).copied().unwrap_or(true);
                match input
                    .resolve
                    .then(|| resolve_both_inserted(p, left_first))
                    .flatten()
                {
                    Some((content, lines)) => {
                        let (ls, rs) = input.path_seals.get(path).cloned().unwrap_or_default();
                        resolved.extend(lines.into_iter().map(|(after_line, contains_main)| {
                            FoldResolution {
                                path: path.clone(),
                                after_line,
                                contains_main,
                                left_first,
                                left_seal: ls.clone(),
                                right_seal: rs.clone(),
                            }
                        }));
                        files.insert(path.clone(), Some(content));
                    }
                    None => conflicts.push((path.clone(), ranges)),
                }
            }
        }
    }
    let outcome = fold_checked(input, files, conflicts);
    if !matches!(outcome, FoldOutcome::Folded { .. }) {
        resolved.clear();
    }
    (outcome, resolved)
}

/// The conflict and survival checks over a fold's merged files.
fn fold_checked(
    input: &FoldInput,
    files: BTreeMap<String, Option<String>>,
    conflicts: Vec<(String, Vec<(usize, usize)>)>,
) -> FoldOutcome {
    if !conflicts.is_empty() {
        return FoldOutcome::Skipped(Skip {
            worktree: input.worktree.clone(),
            paths: conflicts.iter().map(|(p, _)| p.clone()).collect(),
            reason: SkipReason::Conflict {
                regions: conflicts
                    .iter()
                    .flat_map(|(p, rs)| rs.iter().map(move |(a, b)| (p.clone(), *a, *b)))
                    .collect(),
            },
            losses: Vec::new(),
            left_seal: input.left_seal.clone(),
            right_seal: input.right_seal.clone(),
            dir: None,
            specs: Vec::new(),
        });
    }
    // Survival of the fold: every side's additions over the base are in the
    // result (a converge seal is never evidence that a line was meant to
    // go, so only the caller's excused removals may be missing).
    let mut losses = Vec::new();
    for (path, p) in &input.paths {
        let merged = match files.get(path) {
            Some(m) => m.clone(),
            None => p.left.clone(),
        };
        let Some(sides) = input.sides.get(path) else {
            continue;
        };
        let none = HashMap::new();
        losses.extend(merge_losses_informed(
            path,
            p.base.as_deref().unwrap_or(""),
            sides,
            input.excused.get(path).unwrap_or(&none),
            merged.as_deref().unwrap_or(""),
            &[],
        ));
    }
    if !losses.is_empty() {
        let mut paths: Vec<String> = losses.iter().map(|l| l.path.clone()).collect();
        paths.sort();
        paths.dedup();
        return FoldOutcome::Skipped(Skip {
            worktree: input.worktree.clone(),
            reason: SkipReason::WouldLoseLines,
            paths,
            losses,
            left_seal: input.left_seal.clone(),
            right_seal: input.right_seal.clone(),
            dir: None,
            specs: Vec::new(),
        });
    }
    if files.is_empty() {
        FoldOutcome::Unchanged
    } else {
        FoldOutcome::Folded { files }
    }
}

/// The fold's base commit (A5): the merge base of main's HEAD and the
/// commit recorded on the worktree's last seal, as a full sha. `None` when
/// either commit is not in git or they share no history.
#[cfg(feature = "bridge")]
pub fn fold_base_commit(
    git_dir_or_workdir: &std::path::Path,
    main_head: &str,
    worktree_head: &str,
) -> Option<String> {
    let g = git2::Repository::discover(git_dir_or_workdir).ok()?;
    let a = git2::Oid::from_str(main_head).ok()?;
    let b = git2::Oid::from_str(worktree_head).ok()?;
    g.find_commit(a).ok()?;
    g.find_commit(b).ok()?;
    g.merge_base(a, b).ok().map(|o| o.to_string())
}

/// The content of `path` at `commit`, `Ok(None)` when the commit's tree
/// lacks it; `Err` when the commit cannot be read.
#[cfg(feature = "bridge")]
pub fn content_at_commit(
    git_dir_or_workdir: &std::path::Path,
    commit: &str,
    path: &str,
) -> Result<Option<String>, ()> {
    let g = git2::Repository::discover(git_dir_or_workdir).map_err(|_| ())?;
    let c = g
        .find_commit(git2::Oid::from_str(commit).map_err(|_| ())?)
        .map_err(|_| ())?;
    let tree = c.tree().map_err(|_| ())?;
    let Ok(entry) = tree.get_path(std::path::Path::new(path)) else {
        return Ok(None);
    };
    let blob = g.find_blob(entry.id()).map_err(|_| ())?;
    Ok(Some(String::from_utf8_lossy(blob.content()).into_owned()))
}

// ── Repository glue: gather one worktree's fold inputs from the store ──

/// The plan for one git worktree workspace at finish: what the fold would
/// do, and the facts a converge seal records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFoldPlan {
    /// The workspace (`wt-<git worktree id>`).
    pub workspace: String,
    /// Git's worktree id, from the seals' `origin` (or the workspace name).
    pub worktree: String,
    pub branch: Option<String>,
    /// The done, uncommitted specs whose seals were made there.
    pub specs: Vec<String>,
    /// The newest seal of those specs (the right side's tip).
    pub right_seal: Option<String>,
    /// Main's HEAD seal at planning time.
    pub left_seal: Option<String>,
    /// The merge base used, when it could be read.
    pub base_commit: Option<String>,
    /// The worktree's recorded path is gone (removed): the fold runs from
    /// the store.
    pub path_gone: bool,
    /// The worktree's directory relative to the main checkout.
    pub dir: String,
    pub outcome: FoldOutcome,
    /// Slice 3: the regions the fold resolved (only when folded).
    pub resolutions: Vec<FoldResolution>,
}

impl WorktreeFoldPlan {
    /// "worktree <id> (<dir>)".
    pub fn label(&self) -> String {
        format!("worktree {} ({})", self.worktree, self.dir)
    }
}

/// `path` relative to `from` for display: `../wt-x`, `.claude/worktrees/cc`,
/// or `path` itself when they share no ancestor.
pub fn display_relative(from: &std::path::Path, path: &std::path::Path) -> String {
    // A removed worktree's path no longer exists: canonicalize its nearest
    // existing ancestor and keep the rest, so /var and /private/var agree.
    let canon = |p: &std::path::Path| {
        let mut base = p.to_path_buf();
        let mut rest: Vec<std::ffi::OsString> = Vec::new();
        loop {
            if let Ok(c) = base.canonicalize() {
                return rest.iter().rev().fold(c, |acc, r| acc.join(r));
            }
            match (base.parent(), base.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_os_string());
                    base = parent.to_path_buf();
                }
                _ => return p.to_path_buf(),
            }
        }
    };
    let (from, path) = (canon(from), canon(path));
    let a: Vec<_> = from.components().collect();
    let b: Vec<_> = path.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return path.display().to_string();
    }
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), a.len() - common).collect();
    parts.extend(
        b[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

/// A converge seal written by a finish whose commit has not happened yet
/// (finding 299: the commit can fail after the fold).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingConverged {
    pub worktree: String,
    pub dir: String,
    #[serde(default)]
    pub branch: Option<String>,
    pub seal: String,
    pub right_seal: String,
    pub files: Vec<String>,
    #[serde(default)]
    pub gone: bool,
}

impl PendingConverged {
    /// (worktree id, directory).
    pub fn id_dir(&self) -> (String, String) {
        (self.worktree.clone(), self.dir.clone())
    }
}

/// `.writ/workspaces/<ws>/converged.json`: converge seals not yet in a
/// commit.
pub const PENDING_RECORD: &str = "converged.json";

fn pending_path(repo: &crate::Repository, workspace: &str) -> std::path::PathBuf {
    repo.writ_dir()
        .join("workspaces")
        .join(workspace)
        .join(PENDING_RECORD)
}

/// The converge seals of `workspace` no commit has carried yet.
pub fn pending_converged(repo: &crate::Repository, workspace: &str) -> Vec<PendingConverged> {
    std::fs::read(pending_path(repo, workspace))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Forget the pending converge seals of `workspace` (a commit carried them).
pub fn clear_pending_converged(repo: &crate::Repository, workspace: &str) {
    let _ = std::fs::remove_file(pending_path(repo, workspace));
}

fn add_pending_converged(
    repo: &crate::Repository,
    workspace: &str,
    p: PendingConverged,
) -> crate::error::WritResult<()> {
    let mut all = pending_converged(repo, workspace);
    all.push(p);
    let b = serde_json::to_vec_pretty(&all)?;
    crate::fsutil::atomic_write(&pending_path(repo, workspace), &b)
}

/// The newest seal on main's chain that changed any of `paths`, never a
/// converge seal (finding 299: the conflict line names main's own edit).
pub fn main_seal_changing(repo: &crate::Repository, paths: &[String]) -> Option<String> {
    let head = std::fs::read_to_string(repo.writ_dir().join("workspaces/main/HEAD")).ok()?;
    let mut current = Some(head.trim().to_string()).filter(|s| !s.is_empty());
    let mut walked = 0;
    while let Some(id) = current {
        walked += 1;
        if walked > 5000 {
            return None;
        }
        let seal = repo.load_seal(&id).ok()?;
        if seal.converged_from.is_none() && seal.changes.iter().any(|c| paths.contains(&c.path)) {
            return Some(seal.id);
        }
        current = seal.parent.clone();
    }
    None
}

/// Finding 305: the lines each fold spec's side may lack because another
/// fold spec's seal removed them while its recorded base held them (the
/// informed removal rule survival uses, [`super::survival::informed_removals`]).
/// `changes`: each fold seal's (spec, recorded old version, sealed version)
/// of one path, in seal order; `specs`: the fold specs with a side on it.
pub fn excused_by_seals(
    changes: &[(String, String, String)],
    specs: &[String],
) -> HashMap<String, HashMap<String, usize>> {
    let mut out: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for (by, old, new) in changes {
        let removed = super::survival::informed_removals(old, new);
        for spec in specs.iter().filter(|s| *s != by) {
            let e = out.entry(spec.clone()).or_default();
            for (line, n) in &removed {
                *e.entry((*line).to_string()).or_default() += n;
            }
        }
    }
    out
}

/// Workspaces of the store that are git worktrees, sorted.
pub fn git_worktree_workspaces(repo: &crate::Repository) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(repo.writ_dir().join("workspaces")) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            crate::workspace::WorkspaceConfig::load(repo.writ_dir(), n)
                .is_some_and(|c| c.is_git_worktree())
        })
        .collect();
    out.sort();
    out
}

/// Every seal of `spec` made in `workspace`, oldest first.
#[cfg(feature = "bridge")]
fn seals_in(
    repo: &crate::Repository,
    spec: &str,
    workspace: &str,
) -> crate::error::WritResult<Vec<crate::seal::Seal>> {
    let mut v: Vec<crate::seal::Seal> = repo
        .spec_seals(spec)?
        .into_iter()
        .filter(|s| s.workspace == workspace)
        .collect();
    v.sort_by_key(|s| s.timestamp);
    Ok(v)
}

#[cfg(feature = "bridge")]
fn text(repo: &crate::Repository, hash: Option<&str>) -> crate::error::WritResult<Option<String>> {
    match hash {
        None => Ok(None),
        Some(h) => Ok(Some(
            String::from_utf8_lossy(&repo.object_content(h)?).into_owned(),
        )),
    }
}

/// Plan the fold of git worktree workspace `workspace` into main, for a
/// repository opened in the main checkout. `None` when the worktree has no
/// done, uncommitted spec (nothing to fold).
#[cfg(feature = "bridge")]
pub fn plan_worktree_fold(
    repo: &crate::Repository,
    workspace: &str,
) -> crate::error::WritResult<Option<WorktreeFoldPlan>> {
    plan_worktree_fold_over(repo, workspace, &BTreeMap::new())
}

/// The content main holds for some paths that the store does not show yet:
/// what earlier folds of a dry run would have written (finding 303). A
/// path's entry is its content, `None` when the fold deletes it.
pub type Overlay = BTreeMap<String, Option<String>>;

/// [`plan_worktree_fold`] with `overlay` taken as main's content where it
/// has an entry, so a dry run plans each worktree against main as the
/// worktrees folded before it would leave it (finding 303).
#[cfg(feature = "bridge")]
pub fn plan_worktree_fold_over(
    repo: &crate::Repository,
    workspace: &str,
    overlay: &Overlay,
) -> crate::error::WritResult<Option<WorktreeFoldPlan>> {
    let Some(cfg) = crate::workspace::WorkspaceConfig::load(repo.writ_dir(), workspace) else {
        return Ok(None);
    };
    let specs = repo.list_specs()?;
    // Specs with a seal made in this workspace.
    let mut here: Vec<&crate::spec::Spec> = Vec::new();
    for s in &specs {
        if s.workspace.as_deref() == Some(workspace)
            || !seals_in(repo, &s.id, workspace)?.is_empty()
        {
            here.push(s);
        }
    }
    let fold: Vec<&crate::spec::Spec> = here
        .iter()
        .copied()
        .filter(|s| s.is_committable() && !s.sealed_by.is_empty())
        .collect();
    if fold.is_empty() {
        return Ok(None);
    }
    let mut fold_seals: Vec<crate::seal::Seal> = Vec::new();
    for s in &fold {
        fold_seals.extend(seals_in(repo, &s.id, workspace)?);
    }
    fold_seals.sort_by_key(|s| s.timestamp);
    let last = fold_seals.last().cloned();
    let origin = last.as_ref().and_then(|s| s.origin.clone());
    let mut plan = WorktreeFoldPlan {
        workspace: workspace.to_string(),
        worktree: origin
            .as_ref()
            .map(|o| o.worktree.clone())
            .unwrap_or_else(|| workspace.to_string()),
        branch: origin
            .as_ref()
            .and_then(|o| o.branch.clone())
            .or_else(|| cfg.branch.clone()),
        specs: fold.iter().map(|s| s.id.clone()).collect(),
        right_seal: last.as_ref().map(|s| s.id.clone()),
        left_seal: std::fs::read_to_string(repo.writ_dir().join("workspaces/main/HEAD"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        base_commit: None,
        path_gone: false,
        dir: display_relative(repo.root(), std::path::Path::new(&cfg.path)),
        outcome: FoldOutcome::Unchanged,
        resolutions: Vec::new(),
    };

    // Facts before any merge.
    let wt_root = std::path::PathBuf::from(&cfg.path);
    let same_main = |w: &crate::locate::WorktreeInfo| {
        let a = w.main_root.canonicalize().ok();
        let b = repo.root().canonicalize().ok();
        a.is_some() && a == b
    };
    // Ruling (CC): a missing path is a note and the fold runs from the
    // store; a path that exists but is no longer a worktree of this
    // repository is a skip, since its files cannot be trusted.
    plan.path_gone = !wt_root.exists();
    let not_this =
        !plan.path_gone && !crate::locate::worktree_at(&wt_root).is_some_and(|w| same_main(&w));
    // Slice 3: an agent hooks.log shows still running in the worktree. A
    // removed directory has no one writing in it. When the log names the
    // worktree, it decides; the claim rule below is the fallback.
    let log_live = if plan.path_gone {
        None
    } else {
        live_agents(repo.writ_dir(), &wt_root)
    };
    let live_agent = log_live.as_ref().and_then(|v| v.first().cloned());
    let mut live: Option<(String, String)> = None;
    // A live claim is an open spec there whose holder is running (finding
    // 275's rule). A done spec's claim says nothing: the holder (often the
    // whole Claude Code session) outlives the work it finished.
    for s in here
        .iter()
        .filter(|_| log_live.is_none())
        .filter(|s| s.status != crate::spec::SpecStatus::Complete)
    {
        let Some(holder) = s.claimed_by.as_deref() else {
            continue;
        };
        if matches!(
            crate::doctor::stale_verdict_here(repo.writ_dir(), s),
            crate::doctor::StaleVerdict::Alive(_)
        ) {
            live = Some((s.id.clone(), holder.to_string()));
            break;
        }
    }
    // Unsealed changes: the worktree's own working state, as `writ status`
    // there sees it.
    let main_head = git2::Repository::discover(repo.root()).ok().and_then(|g| {
        g.head()
            .ok()?
            .peel_to_commit()
            .ok()
            .map(|c| c.id().to_string())
    });
    let unsealed: Vec<String> = if plan.path_gone || not_this {
        Vec::new()
    } else {
        crate::Repository::discover(&wt_root)?
            .state()?
            .changes
            .into_iter()
            .map(|c| c.path)
            // Finding 326: a file whose bytes equal main's committed
            // content (a `git merge main` in the worktree brings main's
            // files in, unsealed there) holds nothing to fold.
            .filter(|p| !equals_main_head(repo.root(), main_head.as_deref(), &wt_root, p))
            .collect()
    };
    let base = match (&main_head, origin.as_ref().map(|o| o.head_commit.as_str())) {
        (Some(m), Some(h)) if !h.is_empty() => fold_base_commit(repo.root(), m, h),
        _ => None,
    };
    plan.base_commit = base.clone();
    let facts = PreFold {
        not_this_worktree: not_this.then_some(cfg.path.as_str()),
        live_claim: live.as_ref().map(|(s, h)| (s.as_str(), h.as_str())),
        live_agent: live_agent.as_deref(),
        unsealed: &unsealed,
        base_readable: base.is_some(),
    };
    if let Some(skip) = skip_before_fold(&plan.worktree, facts) {
        let mut skip = skip;
        skip.dir = Some(plan.dir.clone());
        plan.outcome = FoldOutcome::Skipped(skip);
        return Ok(Some(plan));
    }
    let base = base.expect("checked by skip_before_fold");
    let main_head = main_head.expect("a base implies main's HEAD");

    // Right: each path's version at the newest fold seal that recorded it;
    // sides: each fold spec's own last version of the path.
    let mut right: BTreeMap<String, Option<String>> = BTreeMap::new();
    // Slice 3: the fold seal that last recorded each path, and its time.
    let mut right_by: BTreeMap<String, (String, chrono::DateTime<chrono::Utc>)> = BTreeMap::new();
    let mut spec_sides: BTreeMap<String, BTreeMap<String, Option<String>>> = BTreeMap::new();
    for seal in &fold_seals {
        for c in &seal.changes {
            right.insert(c.path.clone(), c.new_hash.clone());
            right_by.insert(c.path.clone(), (seal.id.clone(), seal.timestamp));
            if let Some(sp) = &seal.spec_id {
                spec_sides
                    .entry(c.path.clone())
                    .or_default()
                    .insert(sp.clone(), c.new_hash.clone());
            }
        }
    }
    // Left: the tree finish would commit for main's own done specs, git HEAD
    // elsewhere.
    let in_worktrees: std::collections::HashSet<String> =
        git_worktree_workspaces(repo).into_iter().collect();
    let mut main_done: Vec<String> = Vec::new();
    for s in specs.iter().filter(|s| s.is_committable()) {
        let any_wt = repo
            .spec_seals(&s.id)?
            .iter()
            .any(|x| in_worktrees.contains(&x.workspace));
        if !any_wt {
            main_done.push(s.id.clone());
        }
    }
    let staged = if main_done.is_empty() {
        HashMap::new()
    } else {
        super::survival::finish_tree(repo, &main_done)?.0
    };
    let main_index =
        crate::index::Index::load(&repo.writ_dir().join("workspaces/main/index.json"))?;
    let mut input = FoldInput {
        worktree: plan.worktree.clone(),
        left_seal: plan.left_seal.clone(),
        right_seal: plan.right_seal.clone(),
        resolve: crate::config::worktree_resolve(repo.writ_dir()),
        ..Default::default()
    };
    for (path, r) in &right {
        let b = content_at_commit(repo.root(), &base, path).map_err(|()| {
            crate::error::WritError::Other(format!("cannot read {path} at {base}"))
        })?;
        // Left: what finish would commit for main's own done specs, else
        // main's sealed state (its index, which a converge seal updates, so
        // folding again changes nothing: A10), else git HEAD.
        let left = match (staged.get(path), main_index.get_hash(path)) {
            _ if overlay.contains_key(path) => overlay[path].clone(),
            (Some(c), _) => c.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()),
            (None, Some(h)) => text(repo, Some(h))?,
            (None, None) => content_at_commit(repo.root(), &main_head, path).map_err(|()| {
                crate::error::WritError::Other(format!("cannot read {path} at {main_head}"))
            })?,
        };
        let r = text(repo, r.as_deref())?;
        let mut sides: Vec<(String, String)> = Vec::new();
        if let Some(l) = &left {
            sides.push(("main".to_string(), l.clone()));
        }
        for (sp, h) in spec_sides.get(path).into_iter().flatten() {
            if let Some(t) = text(repo, h.as_deref())? {
                sides.push((sp.clone(), t));
            }
        }
        input.sides.insert(path.clone(), sides);
        // Finding 305: a fold seal that removed a line its recorded base held
        // removed it on purpose; another fold spec's side may lack it.
        let mut changes: Vec<(String, String, String)> = Vec::new();
        for seal in &fold_seals {
            let Some(sp) = &seal.spec_id else { continue };
            for c in seal.changes.iter().filter(|c| &c.path == path) {
                let old = text(repo, c.old_hash.as_deref())?.unwrap_or_default();
                let new = text(repo, c.new_hash.as_deref())?.unwrap_or_default();
                changes.push((sp.clone(), old, new));
            }
        }
        let specs_here: Vec<String> = spec_sides
            .get(path)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        input
            .excused
            .insert(path.clone(), excused_by_seals(&changes, &specs_here));
        // Slice 3: in a resolved region the older seal's lines go first;
        // main's change with no seal of its own (committed history) is older.
        if input.resolve {
            let main_seal = main_seal_changing(repo, std::slice::from_ref(path));
            let main_at = main_seal
                .as_deref()
                .and_then(|id| repo.load_seal(id).ok())
                .map(|s| s.timestamp);
            let wt = right_by.get(path);
            let left_first = match (main_at, wt) {
                (Some(m), Some((_, w))) => m <= *w,
                _ => true,
            };
            input.left_first.insert(path.clone(), left_first);
            input
                .path_seals
                .insert(path.clone(), (main_seal, wt.map(|(id, _)| id.clone())));
        }
        input.paths.insert(
            path.clone(),
            FoldPath {
                base: b,
                left,
                right: r,
            },
        );
    }
    let (outcome, resolutions) = fold_worktree_with(&input);
    plan.outcome = outcome;
    plan.resolutions = resolutions;
    if let FoldOutcome::Skipped(skip) = &mut plan.outcome {
        skip.dir = Some(plan.dir.clone());
        if matches!(skip.reason, SkipReason::Conflict { .. }) {
            skip.left_seal = main_seal_changing(repo, &skip.paths);
            // Finding 325: the spec whose seal last recorded each path.
            skip.specs = skip
                .paths
                .iter()
                .filter_map(|p| {
                    let (seal_id, _) = right_by.get(p)?;
                    let spec = fold_seals
                        .iter()
                        .find(|s| &s.id == seal_id)
                        .and_then(|s| s.spec_id.clone())?;
                    Some((p.clone(), spec))
                })
                .collect();
        }
    }
    Ok(Some(plan))
}

/// Apply a planned fold in the main checkout: write the folded files and
/// record one converge seal (no spec, agent `convergence`, parent = main's
/// HEAD) whose signed `converged_from` names the inputs. `Ok(None)` when the
/// plan folds nothing (unchanged or skipped). `repo` must be open on main.
pub fn apply_worktree_fold(
    repo: &mut crate::Repository,
    plan: &WorktreeFoldPlan,
) -> crate::error::WritResult<Option<crate::seal::Seal>> {
    let FoldOutcome::Folded { files } = &plan.outcome else {
        return Ok(None);
    };
    if repo.active_workspace() != "main" {
        return Err(crate::error::WritError::Other(format!(
            "a worktree fold runs in the main checkout, not workspace '{}'",
            repo.active_workspace()
        )));
    }
    let (Some(base), Some(right)) = (&plan.base_commit, &plan.right_seal) else {
        return Err(crate::error::WritError::Other(
            "a folded plan records its base commit and right seal".into(),
        ));
    };
    for (path, content) in files {
        let abs = repo.root().join(path);
        crate::own_writes::note(repo.writ_dir(), path);
        match content {
            Some(c) => {
                if let Some(parent) = abs.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&abs, c)?;
            }
            None => {
                if abs.exists() {
                    std::fs::remove_file(&abs)?;
                }
            }
        }
    }
    repo.set_converged_from(Some(crate::seal::ConvergedFrom {
        worktree: plan.worktree.clone(),
        branch: plan.branch.clone(),
        base_commit: base.clone(),
        right_seal: right.clone(),
        left_seal: plan.left_seal.clone(),
        resolutions: plan
            .resolutions
            .iter()
            .map(FoldResolution::to_json)
            .collect(),
    }));
    let paths: Vec<String> = files.keys().cloned().collect();
    let sealed = repo.seal_paths(
        crate::seal::AgentIdentity {
            id: "convergence".to_string(),
            agent_type: crate::seal::AgentType::Agent,
        },
        format!(
            "converge worktree {} ({} file(s)) from {}",
            plan.worktree,
            paths.len(),
            &right[..12.min(right.len())]
        ),
        None,
        crate::seal::TaskStatus::Complete,
        crate::seal::Verification::default(),
        &paths,
        false,
    );
    repo.set_converged_from(None);
    let sealed = sealed?;
    add_pending_converged(
        repo,
        &plan.workspace,
        PendingConverged {
            worktree: plan.worktree.clone(),
            dir: plan.dir.clone(),
            branch: plan.branch.clone(),
            seal: sealed.id.clone(),
            right_seal: right.clone(),
            files: paths.clone(),
            gone: plan.path_gone,
        },
    )?;
    Ok(Some(sealed))
}

/// Sprint 12 item 2 slice 2 (3): the order finish folds worktrees in, by
/// [`super::compute_merge_order`]: the worktree whose sealed paths overlap
/// least with what is already folded first, then the one with more seals,
/// then the workspace name. For edits at different lines the result does
/// not depend on the order (three way merges of disjoint hunks commute);
/// when two worktrees change the same lines, the order decides which one
/// is skipped, and this makes that choice the same whatever the worktrees
/// are named or when they were made, unless they tie on overlap and seals.
pub fn fold_order(repo: &crate::Repository) -> crate::error::WritResult<Vec<String>> {
    let wss = git_worktree_workspaces(repo);
    let specs = repo.list_specs()?;
    let mut candidates = Vec::new();
    for ws in &wss {
        let mut files = std::collections::HashSet::new();
        let mut seals = 0usize;
        for s in specs.iter().filter(|s| s.is_committable()) {
            for seal in repo
                .spec_seals(&s.id)?
                .into_iter()
                .filter(|x| &x.workspace == ws)
            {
                seals += 1;
                files.extend(seal.changes.into_iter().map(|c| c.path));
            }
        }
        candidates.push(super::MergeCandidate {
            spec_id: ws.clone(),
            modified_files: files,
            seal_count: seals,
        });
    }
    Ok(super::compute_merge_order(
        &candidates,
        &std::collections::HashSet::new(),
    ))
}

/// `.writ/workspaces/<ws>/skipped.json`: the last finish that skipped this
/// worktree, so the skip is not forgotten (ruling, CC 2026-12-27).
pub const SKIP_RECORD: &str = "skipped.json";

/// Record `skip` for `workspace` under main's store, or clear the record
/// when the worktree folded (`None`). Advisory: a failed write is ignored.
pub fn record_skip(repo: &crate::Repository, workspace: &str, skip: Option<&Skip>) {
    let path = repo
        .writ_dir()
        .join("workspaces")
        .join(workspace)
        .join(SKIP_RECORD);
    match skip {
        None => {
            let _ = std::fs::remove_file(&path);
        }
        Some(s) => {
            let rec = serde_json::json!({
                "skipped_at": chrono::Utc::now().to_rfc3339(),
                "worktree": s.worktree,
                "reason": s.word(),
                "line": s.line(),
                "paths": s.paths,
            });
            if let Ok(b) = serde_json::to_vec_pretty(&rec) {
                let _ = crate::fsutil::write_advisory(&path, &b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Option<String> {
        Some(t.to_string())
    }

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn input(paths: Vec<(&str, FoldPath)>) -> FoldInput {
        let mut sides = BTreeMap::new();
        let mut map = BTreeMap::new();
        for (path, p) in paths {
            let mut v = Vec::new();
            if let Some(l) = &p.left {
                v.push(("main".to_string(), l.clone()));
            }
            if let Some(r) = &p.right {
                v.push(("wt-spec".to_string(), r.clone()));
            }
            sides.insert(path.to_string(), v);
            map.insert(path.to_string(), p);
        }
        FoldInput {
            worktree: "wt-a".into(),
            left_seal: Some("1111111111112222".into()),
            right_seal: Some("aaaaaaaaaaaabbbb".into()),
            paths: map,
            sides,
            excused: BTreeMap::new(),
            ..Default::default()
        }
    }

    /// A1: worktree and main edit different lines of one file.
    #[test]
    fn a1_different_lines_of_one_file_fold_clean_and_hold_both() {
        let base = lines(10);
        let left = base.replace("line 2\n", "main edit\n");
        let right = base.replace("line 8\n", "worktree edit\n");
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&left),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("A1: clean fold expected, got {out:?}");
        };
        let m = files["f.txt"].as_deref().unwrap();
        assert!(
            m.contains("main edit\n") && m.contains("worktree edit\n"),
            "{m}"
        );
        assert!(!m.contains("line 2\n") && !m.contains("line 8\n"), "{m}");
    }

    /// A2: both edit the same lines: the worktree is skipped whole and the
    /// line names the path.
    #[test]
    fn a2_same_lines_skip_the_whole_worktree_naming_the_path() {
        let base = lines(5);
        let other = "other.txt";
        let out = fold_worktree(&input(vec![
            (
                "f.txt",
                FoldPath {
                    base: s(&base),
                    left: s(&base.replace("line 3\n", "main\n")),
                    right: s(&base.replace("line 3\n", "worktree\n")),
                },
            ),
            (
                other,
                FoldPath {
                    base: None,
                    left: None,
                    right: s("new\n"),
                },
            ),
        ]));
        let FoldOutcome::Skipped(skip) = out else {
            panic!("A2: skip expected, got {out:?}");
        };
        assert_eq!(
            skip.reason,
            SkipReason::Conflict {
                regions: vec![("f.txt".into(), 3, 3)]
            }
        );
        assert_eq!(skip.paths, vec!["f.txt".to_string()]);
        let line = skip.line();
        assert_eq!(
            line,
            "worktree wt-a not converged: changed in main (seal 111111111111) and in wt-a (seal aaaaaaaaaaaa): f.txt line 3; in wt-a, take main's f.txt line 3 into your copy and seal it, then finish again"
        );
        assert!(!line.contains(other), "{line}");
    }

    /// A3: forked from a stale base; main added lines to the same file after
    /// the fork. Every main line is kept and the worktree's lines are added.
    #[test]
    fn a3_stale_base_keeps_every_line_main_added_after_the_fork() {
        let base = lines(10);
        let left = base
            .replace("line 1\n", "line 1\nmain after fork a\n")
            .replace("line 5\n", "line 5\nmain after fork b\n");
        let right = base.replace("line 9\n", "line 9\nworktree line\n");
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&left),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("A3: clean fold expected, got {out:?}");
        };
        let m = files["f.txt"].as_deref().unwrap();
        for l in ["main after fork a", "main after fork b", "worktree line"] {
            assert!(m.contains(l), "A3: {l} kept: {m}");
        }
    }

    /// A4: only the paths given take part; a path the worktree sealed as it
    /// already is on main changes nothing.
    #[test]
    fn a4_a_path_main_holds_already_is_not_changed() {
        let out = fold_worktree(&input(vec![(
            "same.txt",
            FoldPath {
                base: s("a\n"),
                left: s("a\nb\n"),
                right: s("a\n"),
            },
        )]));
        assert_eq!(out, FoldOutcome::Unchanged, "A4: main's version stays");
    }

    /// A10: a second fold of the same worktree, with main now holding the
    /// result, is a no op.
    #[test]
    fn a10_folding_again_after_main_holds_the_result_is_unchanged() {
        let base = lines(6);
        let left = base.replace("line 1\n", "main\n");
        let right = base.replace("line 6\n", "wt\n");
        let first = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&left),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = first else {
            panic!("{first:?}");
        };
        let now = files["f.txt"].clone();
        let again = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: now,
                right: s(&right),
            },
        )]));
        assert_eq!(again, FoldOutcome::Unchanged);
    }

    /// A deletion on one side and an edit on the other is a conflict, never
    /// a silent pick.
    #[test]
    fn delete_against_modify_is_a_conflict() {
        for (left, right) in [(None, s("x\nchanged\n")), (s("x\nchanged\n"), None)] {
            let out = fold_worktree(&input(vec![(
                "f.txt",
                FoldPath {
                    base: s("x\ny\n"),
                    left,
                    right,
                },
            )]));
            assert!(
                matches!(&out, FoldOutcome::Skipped(k) if matches!(k.reason, SkipReason::Conflict { .. })),
                "{out:?}"
            );
        }
    }

    /// The worktree deleting a file main left alone folds as a deletion.
    #[test]
    fn a_deletion_main_did_not_touch_folds() {
        let out = fold_worktree(&input(vec![(
            "gone.txt",
            FoldPath {
                base: s("x\n"),
                left: s("x\n"),
                right: None,
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("{out:?}");
        };
        assert_eq!(files["gone.txt"], None);
    }

    /// A6 at the engine: a merge result that lacks a side's sealed addition
    /// is refused, with what would be lost, and nothing is folded. (A clean
    /// diff3 keeps both sides' additions, so the case is built with a side
    /// that sealed a line neither merge input carries.)
    #[test]
    fn a6_a_result_missing_a_sealed_line_is_refused_not_folded() {
        let base = lines(4);
        let mut inp = input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&base.replace("line 1\n", "main\n")),
                right: s(&base.replace("line 4\n", "wt\n")),
            },
        )]);
        inp.sides.get_mut("f.txt").unwrap().push((
            "main-spec".into(),
            base.replace("line 2\n", "line 2\nsealed on main, not in left\n"),
        ));
        let out = fold_worktree(&inp);
        let FoldOutcome::Skipped(skip) = out else {
            panic!("A6: refusal expected, got {out:?}");
        };
        assert_eq!(skip.reason, SkipReason::WouldLoseLines);
        assert_eq!(skip.losses[0].spec, "main-spec");
        assert!(
            skip.line().contains("drop 1 sealed line(s) in f.txt"),
            "{}",
            skip.line()
        );
        // An excused removal (a seal that removed it knowingly) is not a loss.
        let mut ok = HashMap::new();
        ok.insert("sealed on main, not in left".to_string(), 1usize);
        let mut by_spec = HashMap::new();
        by_spec.insert("main-spec".to_string(), ok);
        inp.excused.insert("f.txt".into(), by_spec);
        assert!(matches!(fold_worktree(&inp), FoldOutcome::Folded { .. }));
    }

    /// A9, A11: the reasons known before any merge, each one line.
    #[test]
    fn a9_a11_skip_reasons_before_the_merge() {
        let ok = PreFold {
            base_readable: true,
            ..Default::default()
        };
        assert_eq!(skip_before_fold("wt-a", ok), None);
        let two = ["b.txt".to_string(), "a.txt".to_string()];
        let k = skip_before_fold(
            "wt-a",
            PreFold {
                unsealed: &two,
                ..ok
            },
        )
        .unwrap();
        assert_eq!(k.reason, SkipReason::Unsealed);
        assert_eq!(k.paths, vec!["a.txt".to_string(), "b.txt".to_string()]);
        assert_eq!(
            k.line(),
            "worktree wt-a has unsealed changes: a.txt, b.txt; seal them, then finish again"
        );
        let k = skip_before_fold(
            "wt-a",
            PreFold {
                base_readable: false,
                ..ok
            },
        )
        .unwrap();
        assert_eq!(k.reason, SkipReason::NoBase);
        let live = PreFold {
            live_claim: Some(("s1", "agent-x")),
            unsealed: &two,
            base_readable: false,
            ..ok
        };
        let k = skip_before_fold("wt-a", live).unwrap();
        assert_eq!(
            k.reason,
            SkipReason::LiveClaim {
                spec: "s1".into(),
                holder: "agent-x".into()
            },
            "a live claim is named before unsealed changes"
        );
        assert!(
            k.line().contains("'agent-x', which is still running"),
            "{}",
            k.line()
        );
        assert_eq!(
            k.line(),
            "worktree wt-a is live: spec 's1' is claimed by 'agent-x', which is still running; finish again after it stops"
        );
        let gone = PreFold {
            not_this_worktree: Some("/tmp/wt-a"),
            ..live
        };
        let k = skip_before_fold("wt-a", gone).unwrap();
        assert_eq!(
            k.reason,
            SkipReason::NotThisWorktree {
                path: "/tmp/wt-a".into()
            }
        );
        assert!(
            k.line()
                .contains("/tmp/wt-a is no longer a git worktree of this checkout"),
            "{}",
            k.line()
        );
        for k in [
            skip_before_fold(
                "wt-a",
                PreFold {
                    unsealed: &two,
                    ..ok
                },
            )
            .unwrap(),
            skip_before_fold("wt-a", live).unwrap(),
            skip_before_fold("wt-a", gone).unwrap(),
        ] {
            assert!(!k.line().contains('\n'), "one line: {}", k.line());
            assert!(k.line().starts_with("worktree wt-a "), "{}", k.line());
        }
    }

    /// A5: the base is the merge base of main's HEAD and the commit on the
    /// worktree's last seal, so a commit the agent made on its branch after
    /// an earlier seal is the worktree's work, not main deleting it.
    #[cfg(feature = "bridge")]
    #[test]
    fn a5_base_from_the_last_seals_commit_keeps_the_agents_committed_line() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("f.txt"), lines(10)).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "fork point"]);
        let fork = git(&["rev-parse", "HEAD"]);
        // The worktree's branch: the agent commits a line on it.
        git(&["checkout", "-q", "-b", "wt"]);
        let agent = lines(10).replace("line 9\n", "line 9\nagent committed\n");
        std::fs::write(root.join("f.txt"), &agent).unwrap();
        git(&["commit", "-q", "-am", "agent"]);
        let wt_head = git(&["rev-parse", "HEAD"]);
        // Main moves on.
        git(&["checkout", "-q", "main"]);
        let main = lines(10).replace("line 1\n", "line 1\nmain later\n");
        std::fs::write(root.join("f.txt"), &main).unwrap();
        git(&["commit", "-q", "-am", "main later"]);
        let main_head = git(&["rev-parse", "HEAD"]);

        let base = fold_base_commit(root, &main_head, &wt_head).unwrap();
        assert_eq!(base, fork, "A5: the merge base, not the branch head");
        let base_text = content_at_commit(root, &base, "f.txt").unwrap();
        let right = format!("{agent}sealed after the commit\n");
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: base_text,
                left: s(&main),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("A5: {out:?}");
        };
        let m = files["f.txt"].as_deref().unwrap();
        for l in ["agent committed", "main later", "sealed after the commit"] {
            assert!(m.contains(l), "A5: {l} kept: {m}");
        }
        // The wrong base (the branch head) would read main as deleting the
        // agent's committed line: the reason the base is the merge base.
        let wrong = content_at_commit(root, &wt_head, "f.txt").unwrap();
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: wrong,
                left: s(&main),
                right: s(&right),
            },
        )]));
        if let FoldOutcome::Folded { files } = out {
            assert!(!files["f.txt"]
                .as_deref()
                .unwrap()
                .contains("agent committed"));
        }
        // A commit not in git gives no base (A9 NoBase).
        assert_eq!(
            fold_base_commit(root, &main_head, "0123456789abcdef0123456789abcdef01234567"),
            None
        );
    }

    /// O1 (slice 2 (3)): two worktrees that edit different lines of one file
    /// fold to the same bytes in either order. 200 seeded cases: random
    /// files of 20 to 60 lines, each worktree replacing or inserting lines in
    /// its own band, main editing a third band.
    #[test]
    fn o1_disjoint_edits_fold_to_the_same_bytes_in_either_order() {
        let mut seed: u64 = 0x5eed_2026_1228;
        let mut rnd = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for case in 0..200 {
            let n = 20 + rnd(41) as usize;
            let base: Vec<String> = (1..=n).map(|i| format!("line {i}")).collect();
            // Three bands with a gap of two untouched lines between them.
            let band = n / 3;
            let edit = |rnd: &mut dyn FnMut(u64) -> u64, lo: usize, hi: usize, tag: &str| {
                let mut v = base.clone();
                let mut i = hi.saturating_sub(1);
                while i > lo {
                    match rnd(4) {
                        0 => v[i] = format!("{tag} replaced {i}"),
                        1 => v.insert(i, format!("{tag} inserted {i}")),
                        _ => {}
                    }
                    i -= 1;
                }
                v.join("\n") + "\n"
            };
            let b = base.join("\n") + "\n";
            let main = edit(&mut rnd, 0, band.saturating_sub(2), "main");
            let a = edit(&mut rnd, band + 1, 2 * band - 2, "a");
            let c = edit(&mut rnd, 2 * band + 1, n - 1, "c");
            let fold = |left: &str, right: &str| -> String {
                let out = fold_worktree(&input(vec![(
                    "f.txt",
                    FoldPath {
                        base: s(&b),
                        left: s(left),
                        right: s(right),
                    },
                )]));
                match out {
                    FoldOutcome::Folded { files } => files["f.txt"].clone().unwrap(),
                    FoldOutcome::Unchanged => left.to_string(),
                    FoldOutcome::Skipped(k) => panic!("case {case}: {}", k.line()),
                }
            };
            let ab = fold(&fold(&main, &a), &c);
            let ca = fold(&fold(&main, &c), &a);
            assert_eq!(ab, ca, "case {case}: the order changed the result");
        }
    }

    /// Finding 305: only a removal whose recorded base held the line is
    /// excused, and only for the other specs' sides; a line no seal removed
    /// (or one removed by a seal whose base never held it) is still a loss.
    #[test]
    fn f305_only_informed_removals_by_another_spec_are_excused() {
        let specs = vec!["sa".to_string(), "sb".to_string()];
        let changes = vec![
            (
                "sa".to_string(),
                "x\n".to_string(),
                "x\nadded\n".to_string(),
            ),
            (
                "sb".to_string(),
                "x\nadded\n".to_string(),
                "x\n".to_string(),
            ),
        ];
        let ex = excused_by_seals(&changes, &specs);
        assert_eq!(
            ex["sa"].get("added"),
            Some(&1),
            "sb removed sa's line knowingly"
        );
        assert!(!ex.get("sb").is_some_and(|m| m.contains_key("added")));
        // A seal whose base never held the line excuses nothing.
        let stale = vec![("sb".to_string(), "x\n".to_string(), "x\n".to_string())];
        assert!(excused_by_seals(&stale, &specs)
            .get("sa")
            .is_none_or(|m| m.is_empty()));
        // Through the fold: sa's side holds a line the result lacks; with no
        // excuse it is refused, with sb's informed removal it folds.
        let base = "x\n".to_string();
        let mut inp = input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&base),
                right: s("x\nmore\n"),
            },
        )]);
        inp.sides
            .get_mut("f.txt")
            .unwrap()
            .push(("sa".into(), "x\nadded\n".into()));
        assert!(
            matches!(fold_worktree(&inp), FoldOutcome::Skipped(_)),
            "negative"
        );
        inp.excused.insert("f.txt".into(), ex);
        assert!(
            matches!(fold_worktree(&inp), FoldOutcome::Folded { .. }),
            "positive"
        );
    }

    /// L1 to L5 (core): which agents hooks.log shows running in a worktree.
    #[test]
    fn l_live_agents_from_hook_records() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let main = dir.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        let now = chrono::Utc::now();
        let at = |mins: i64| (now - chrono::Duration::minutes(mins)).to_rfc3339();
        let rec = |event: &str, agent: Option<&str>, root: Option<&std::path::Path>, mins: i64| {
            let mut v = serde_json::json!({"event": event, "outcome": "start",
                "session": "sess-1", "agent_id": agent, "agent_type": "haris",
                "ts": at(mins)});
            if let Some(r) = root {
                v["root"] = serde_json::json!(r.display().to_string());
            }
            v.to_string()
        };
        let run = |lines: &[String]| live_agents_in_log(lines.iter().map(String::as_str), &wt, now);
        // L4: nothing names the worktree; main records never count (L5).
        assert_eq!(run(&[rec("PostToolUse", Some("a1"), None, 1)]), None);
        assert_eq!(run(&[rec("PostToolUse", Some("a1"), Some(&main), 1)]), None);
        // L1: a tool record there and no stop: live, named.
        let l1 = vec![
            rec("SubagentStart", Some("a1"), Some(&wt), 3),
            rec("PostToolUse", Some("a1"), Some(&wt), 2),
        ];
        assert_eq!(run(&l1), Some(vec!["haris (a1)".to_string()]));
        // L2: its SubagentStop after: not live, but the log still decides.
        let mut l2 = l1.clone();
        l2.push(rec("SubagentStop", Some("a1"), None, 1));
        assert_eq!(run(&l2), Some(vec![]));
        // A later record there makes it live again.
        l2.push(rec("PreToolUse", Some("a1"), Some(&wt), 0));
        assert_eq!(run(&l2), Some(vec!["haris (a1)".to_string()]));
        // Another agent's stop ends nothing.
        let mut other = l1.clone();
        other.push(rec("SubagentStop", Some("b2"), None, 1));
        assert_eq!(run(&other).map(|v| v.len()), Some(1));
        // L3: records older than the stale bound say nothing.
        let old = vec![rec("PostToolUse", Some("a1"), Some(&wt), 31)];
        assert_eq!(run(&old), None);
        // A top level session in the worktree: keyed by session, ended by Stop.
        let top = vec![
            rec("UserPromptSubmit", None, Some(&wt), 2),
            rec("PostToolUse", None, Some(&wt), 1),
        ];
        assert_eq!(run(&top), Some(vec!["session sess-1".to_string()]));
        let mut stopped = top.clone();
        stopped.push(rec("Stop", None, None, 0));
        assert_eq!(run(&stopped), Some(vec![]));
        // Garbage lines are skipped.
        let mut junk = l1.clone();
        junk.insert(0, "not json".into());
        assert_eq!(run(&junk).map(|v| v.len()), Some(1));
    }

    /// The backward reader finds a live record at the end of a log larger
    /// than one read step, and stops early on old records.
    #[test]
    fn l_live_agents_reads_the_tail_of_a_large_log() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let writ = dir.path().join(".writ");
        std::fs::create_dir_all(&writ).unwrap();
        let old = (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339();
        let mut text = String::new();
        let filler = serde_json::json!({"event": "PostToolUse", "outcome": "start",
            "agent_id": "a1", "root": wt.display().to_string(), "ts": old})
        .to_string();
        while text.len() < 3 * LIVE_TAIL_STEP as usize {
            text.push_str(&filler);
            text.push('\n');
        }
        std::fs::write(writ.join("hooks.log"), &text).unwrap();
        assert_eq!(live_agents(&writ, &wt), None, "old records only");
        let fresh = serde_json::json!({"event": "PostToolUse", "outcome": "start",
            "agent_id": "a9", "root": wt.display().to_string(),
            "ts": chrono::Utc::now().to_rfc3339()});
        text.push_str(&fresh.to_string());
        text.push('\n');
        std::fs::write(writ.join("hooks.log"), &text).unwrap();
        assert_eq!(live_agents(&writ, &wt), Some(vec!["a9".to_string()]));
        assert_eq!(live_agents(&dir.path().join("none"), &wt), None);
    }

    #[test]
    fn l_live_agent_skip_line() {
        let s = skip_before_fold(
            "wt-a",
            PreFold {
                live_agent: Some("haris (a1)"),
                live_claim: Some(("s1", "x")),
                base_readable: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(s.word(), "live agent");
        assert_eq!(
            s.line(),
            "worktree wt-a is live: agent haris (a1) is still running; finish again after it stops"
        );
    }

    fn fp(base: &str, left: &str, right: &str) -> FoldPath {
        FoldPath {
            base: Some(base.to_string()),
            left: Some(left.to_string()),
            right: Some(right.to_string()),
        }
    }

    fn resolving(p: FoldPath, left_first: bool) -> (FoldOutcome, Vec<FoldResolution>) {
        let mut inp = input(vec![("f.txt", p)]);
        inp.resolve = true;
        inp.left_first.insert("f.txt".into(), left_first);
        inp.path_seals.insert(
            "f.txt".into(),
            (
                Some("1111111111119999".into()),
                Some("aaaaaaaaaaaa9999".into()),
            ),
        );
        fold_worktree_with(&inp)
    }

    /// R1 (core): both inserted different lines after the same base line:
    /// both kept, the older seal's first, one resolution recorded.
    #[test]
    fn r1_both_inserted_lines_are_kept_in_seal_order() {
        let base = lines(10);
        let left = base.replace("line 5\n", "line 5\nmain a\nmain b\n");
        let right = base.replace("line 5\n", "line 5\nwt a\n");
        let (out, res) = resolving(fp(&base, &left, &right), true);
        let FoldOutcome::Folded { files } = out else {
            panic!("{out:?}")
        };
        let want = base.replace("line 5\n", "line 5\nmain a\nmain b\nwt a\n");
        assert_eq!(files["f.txt"].as_deref(), Some(want.as_str()));
        assert_eq!(res.len(), 1);
        assert_eq!(
            res[0].note("wt-a"),
            "f.txt after line 5: both kept, main's lines first (main seal 111111111111, wt-a seal aaaaaaaaaaaa)"
        );
        let j = res[0].to_json();
        assert_eq!(j["class"], "both-inserted");
        assert_eq!(j["confidence"], 0.9);
        // The worktree's change older: its lines first.
        let (out, res) = resolving(fp(&base, &left, &right), false);
        let FoldOutcome::Folded { files } = out else {
            panic!("{out:?}")
        };
        let want = base.replace("line 5\n", "line 5\nwt a\nmain a\nmain b\n");
        assert_eq!(files["f.txt"].as_deref(), Some(want.as_str()));
        assert!(res[0].note("wt-a").contains("wt-a's lines first"));
    }

    /// Lines both appended at the end are the class when both kept the
    /// base's last line; a different change to the last line is not.
    #[test]
    fn r1_both_appended_at_the_end_resolve_but_a_replaced_last_line_does_not() {
        let base = lines(4);
        let left = format!("{base}main tail\n");
        let right = format!("{base}wt tail\n");
        let (out, res) = resolving(fp(&base, &left, &right), true);
        let FoldOutcome::Folded { files } = out else {
            panic!("{out:?}")
        };
        assert_eq!(
            files["f.txt"].as_deref(),
            Some(format!("{base}main tail\nwt tail\n").as_str())
        );
        assert_eq!(res.len(), 1);
        let left = base.replace("line 4\n", "main 4\n");
        let right = base.replace("line 4\n", "wt 4\n");
        let (out, res) = resolving(fp(&base, &left, &right), true);
        assert!(matches!(out, FoldOutcome::Skipped(_)), "{out:?}");
        assert!(res.is_empty());
    }

    /// R2, R7 (core): replace against replace, import blocks, insertions
    /// sharing a line, and resolve off all skip with the conflict.
    #[test]
    fn r2_r7_every_other_shape_skips_as_a_conflict() {
        let base = lines(10);
        let skipped = |p: FoldPath, resolve: bool| {
            let mut inp = input(vec![("f.txt", p)]);
            inp.resolve = resolve;
            let (out, res) = fold_worktree_with(&inp);
            assert!(res.is_empty());
            match out {
                FoldOutcome::Skipped(s) => matches!(s.reason, SkipReason::Conflict { .. }),
                _ => false,
            }
        };
        // Replace against replace.
        let l = base.replace("line 5\n", "main 5\n");
        let r = base.replace("line 5\n", "wt 5\n");
        assert!(skipped(fp(&base, &l, &r), true), "replace");
        // Import blocks (import accumulation stays out in 0.4.8).
        let l = base.replace("line 5\n", "line 5\nimport os\n");
        let r = base.replace("line 5\n", "line 5\nimport sys\n");
        assert!(skipped(fp(&base, &l, &r), true), "imports");
        // Insertions sharing a line (superset or overlap).
        let l = base.replace("line 5\n", "line 5\nshared\nmain\n");
        let r = base.replace("line 5\n", "line 5\nshared\n");
        let sh = fp(&base, &l, &r);
        let mut inp = input(vec![("f.txt", sh.clone())]);
        inp.resolve = true;
        assert!(
            resolve_both_inserted(&sh, true).is_none(),
            "{:?}",
            fold_worktree_with(&inp)
        );
        // R6 (core): resolve off.
        let l = base.replace("line 5\n", "line 5\nmain a\n");
        let r = base.replace("line 5\n", "line 5\nwt a\n");
        assert!(skipped(fp(&base, &l, &r), false), "resolve off");
        // One region in the class and one outside: the whole worktree skips.
        let l = base
            .replace("line 2\n", "line 2\nmain a\n")
            .replace("line 8\n", "main 8\n");
        let r = base
            .replace("line 2\n", "line 2\nwt a\n")
            .replace("line 8\n", "wt 8\n");
        assert!(skipped(fp(&base, &l, &r), true), "mixed");
    }

    /// The conflict region of one path, as the skip line names it.
    fn region_of(base: &str, left: &str, right: &str) -> Vec<(String, usize, usize)> {
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(base),
                left: s(left),
                right: s(right),
            },
        )]));
        match out {
            FoldOutcome::Skipped(Skip {
                reason: SkipReason::Conflict { regions },
                ..
            }) => regions,
            other => panic!("conflict expected, got {other:?}"),
        }
    }

    /// Finding 316: the same line changed differently in main and the
    /// worktree is named by its own number, the last line included (it read
    /// one past the end), in a one line file, and with or without a
    /// trailing newline.
    #[test]
    fn f316_a_conflict_names_the_changed_line_the_last_one_included() {
        let base = lines(5);
        for k in 1..=5 {
            let l = base.replace(&format!("line {k}\n"), "main\n");
            let r = base.replace(&format!("line {k}\n"), "worktree\n");
            assert_eq!(
                region_of(&base, &l, &r),
                vec![("f.txt".to_string(), k, k)],
                "line {k}"
            );
        }
        // A one line file.
        assert_eq!(
            region_of("only\n", "main\n", "worktree\n"),
            vec![("f.txt".to_string(), 1, 1)]
        );
        // A two line file, the last line (Bri's README shape).
        assert_eq!(
            region_of("a\nb\n", "a\nmain\n", "a\nworktree\n"),
            vec![("f.txt".to_string(), 2, 2)]
        );
        // No trailing newline anywhere.
        assert_eq!(
            region_of("a\nb\nc", "a\nb\nmain", "a\nb\nworktree"),
            vec![("f.txt".to_string(), 3, 3)]
        );
        // The base has no trailing newline and both sides add one while
        // changing the last line differently.
        assert_eq!(
            region_of("a\nb", "a\nmain\n", "a\nworktree\n"),
            vec![("f.txt".to_string(), 2, 2)]
        );
        // The last two lines replaced on both sides: lines 4 to 5.
        let l = base.replace("line 4\nline 5\n", "m4\nm5\n");
        let r = base.replace("line 4\nline 5\n", "w4\nw5\n");
        assert_eq!(region_of(&base, &l, &r), vec![("f.txt".to_string(), 4, 5)]);
    }

    /// Finding 325: the conflict line names the seal command with the
    /// worktree spec that last recorded each path, one command per spec,
    /// and keeps the plain words when no spec is known.
    #[test]
    fn f325_the_conflict_line_names_the_seal_command() {
        let mut skip = Skip {
            worktree: "wt-a".into(),
            reason: SkipReason::Conflict {
                regions: vec![("a.txt".into(), 5, 5), ("b.txt".into(), 2, 3)],
            },
            paths: vec!["a.txt".into(), "b.txt".into()],
            losses: Vec::new(),
            left_seal: None,
            right_seal: None,
            dir: Some("../wt-a".into()),
            specs: vec![("a.txt".into(), "s1".into()), ("b.txt".into(), "s1".into())],
        };
        assert!(
            skip.line().ends_with(
                "in ../wt-a, take main's a.txt line 5 and b.txt lines 2 to 3 into your copy and seal it with `writ seal --spec s1 --paths a.txt,b.txt`, then finish again"
            ),
            "{}",
            skip.line()
        );
        skip.specs = vec![("a.txt".into(), "s1".into()), ("b.txt".into(), "s2".into())];
        assert!(
            skip.line().contains(
                "seal it with `writ seal --spec s1 --paths a.txt` and `writ seal --spec s2 --paths b.txt`, then finish again"
            ),
            "{}",
            skip.line()
        );
        skip.specs.clear();
        assert!(
            skip.line()
                .ends_with("into your copy and seal it, then finish again"),
            "{}",
            skip.line()
        );
    }

    /// Finding 325 (core): a worktree region that holds main's region in
    /// order resolves to the worktree's lines, recorded under its own
    /// class; a region missing one of main's lines, or holding them out
    /// of order, does not; an empty main region is never this class.
    #[test]
    fn f325_contains_main_class() {
        let base = lines(6);
        let l = base.replace("line 3\n", "m1\nm2\n");
        let good = base.replace("line 3\n", "m1\nw\nm2\n");
        let (content, at) = resolve_both_inserted(&fp(&base, &l, &good), true).expect("resolves");
        assert_eq!(content, good);
        assert_eq!(at, vec![(2, Some((3, 3)))]);
        let (out, res) = resolving(fp(&base, &l, &good), true);
        assert!(matches!(out, FoldOutcome::Folded { .. }), "{out:?}");
        assert_eq!(res[0].to_json()["class"], CONTAINS_CLASS);
        assert_eq!(res[0].to_json()["lines"], serde_json::json!([3, 3]));
        assert_eq!(
            FoldResolution::from_json(&res[0].to_json()),
            Some(res[0].clone())
        );
        assert!(res[0]
            .note("wt-a")
            .starts_with("f.txt line 3: wt-a's lines kept, they hold main's (main seal "));
        for bad in ["m1\nw\n", "m2\nm1\nw\n"] {
            let r = base.replace("line 3\n", bad);
            assert!(
                resolve_both_inserted(&fp(&base, &l, &r), true).is_none(),
                "{bad:?}"
            );
        }
        // The last line replaced (finding 316's shape) is named right.
        let base = lines(4);
        let l = base.replace("line 4\n", "m4\n");
        let r = base.replace("line 4\n", "m4\nw4\n");
        let (_, at) = resolve_both_inserted(&fp(&base, &l, &r), true).expect("resolves");
        assert_eq!(at[0].1, Some((4, 4)));
    }
}
