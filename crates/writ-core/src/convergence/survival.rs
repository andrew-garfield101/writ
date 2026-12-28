//! Survival checks: no line a spec added is lost without being reported.
//!
//! Two checks, both run before anything is written or staged:
//!
//! - **Merge survival** (finding 45). For each input side of a merge, every
//!   line it added relative to the merge base must appear in the merged
//!   output, in order, unless a reported conflict covers that base range.
//!   A miss becomes an escalation naming the spec, the path and the lines.
//! - **Own-line survival** (finding 42). A seal must not revert lines that
//!   earlier seals of the same spec added. That is the shape of a seal that
//!   captured another agent's version of the file from disk: the spec's own
//!   hunk goes back to the base text, or disappears, and nothing replaces
//!   it. Edits that replace an own line with new text are not losses.
//!
//! Both checks align with [`crate::diff::diff_ops`] (linear-space Myers), so
//! "appears in order" means "kept by a longest common subsequence".

use std::collections::{HashMap, HashSet};

/// Finding 308: line counts keyed by line, with the diff's fast hasher.
pub type LineCounts<'a> = crate::diff::LineMap<&'a str, usize>;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::{ConflictRegion, PipelineEscalation};
use crate::diff::{diff_ops, EditOp};
use crate::seal::{ChangeType, Seal};

/// `conflict_class` of a merge survival escalation.
pub const MERGE_LOSS_CLASS: &str = "merge_survival_loss";
/// `conflict_class` of an own-line survival escalation.
pub const OWN_LINE_LOSS_CLASS: &str = "own_line_removed";
/// `conflict_class` of a resurrection escalation (finding 62).
pub const MERGE_RESURRECTION_CLASS: &str = "merge_resurrection";

/// Which check found the loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossKind {
    /// A merge output lacks lines one input side added.
    Merge,
    /// A seal reverts lines earlier seals of the same spec added.
    OwnLines,
    /// A merge output brings back lines a descendant spec removed from the
    /// version it continued (finding 62). `spec` is the removing spec and
    /// `ranges` are line numbers in the merge output.
    Resurrected,
}

/// Lines a spec added that a merge or a seal would lose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurvivalLoss {
    pub kind: LossKind,
    /// Spec whose lines are lost.
    pub spec: String,
    /// Repository-relative path.
    pub path: String,
    /// 1-based inclusive line ranges in the spec's own version of the file.
    pub ranges: Vec<(usize, usize)>,
    /// The lost lines, in order.
    pub lines: Vec<String>,
    /// Own-line check only: the foreign lines in the recorded file that made
    /// the removal look like a capture of another agent's version (finding
    /// 56), first occurrences in file order, at most [`MAX_FOREIGN_SHOWN`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign: Vec<String>,
}

/// Foreign lines kept on a [`SurvivalLoss`] for display.
pub const MAX_FOREIGN_SHOWN: usize = 10;

impl SurvivalLoss {
    /// Number of lost lines.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// `3`, `3-5, 9` style rendering of [`Self::ranges`].
    pub fn ranges_label(&self) -> String {
        self.ranges
            .iter()
            .map(|&(a, b)| {
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The same loss as a convergence escalation. `other` names the
    /// version the lines are missing from (the merge output or the seal).
    pub fn to_escalation(&self, other: &str) -> PipelineEscalation {
        let (class, action) = match self.kind {
            LossKind::Merge => (
                MERGE_LOSS_CLASS,
                "Merge output dropped lines this spec sealed; resolve by hand. Nothing was written",
            ),
            LossKind::OwnLines => (
                OWN_LINE_LOSS_CLASS,
                "Seal reverts lines this spec sealed earlier; check the file on disk",
            ),
            LossKind::Resurrected => (
                MERGE_RESURRECTION_CLASS,
                "Merge output brings back lines this spec removed; resolve by hand. Nothing was written",
            ),
        };
        PipelineEscalation {
            file_path: self.path.clone(),
            // file_path carries the path; the reason starts at the lines.
            reason: self
                .to_string()
                .trim_start_matches(&format!("{}: ", self.path))
                .to_string(),
            conflict_class: class.to_string(),
            left_spec: other.to_string(),
            right_spec: self.spec.clone(),
            recommended_action: action.to_string(),
            left_content: None,
            right_content: Some(self.lines.join("\n")),
            suggested_content: None,
            suggestion_confidence: None,
        }
    }
}

impl fmt::Display for SurvivalLoss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            LossKind::Merge => "added by spec",
            LossKind::OwnLines => "sealed earlier by spec",
            LossKind::Resurrected => "of the merge output were removed by spec",
        };
        let outcome = match self.kind {
            LossKind::Resurrected => "and would come back",
            _ => "would be lost",
        };
        let n = self.lines.len();
        write!(
            f,
            "{}: line{} {} {what} '{}' {outcome}",
            self.path,
            if n == 1 { "" } else { "s" },
            self.ranges_label(),
            self.spec,
        )?;
        if let Some(first) = self.lines.first() {
            write!(f, " (\"{}\"", truncate(first, 60))?;
            if n > 1 {
                write!(f, " and {} more", n - 1)?;
            }
            write!(f, ")")?;
        }
        Ok(())
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

/// A range of base lines, 0-based and half-open. A conflict that a merge
/// reported covers its base range; additions anchored there are exempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseSpan {
    pub start: usize,
    pub end: usize,
}

impl BaseSpan {
    /// Covers every addition in the file (a conflict reported for the whole file).
    pub fn whole_file() -> Self {
        Self {
            start: 0,
            end: usize::MAX,
        }
    }

    /// Overlapping or adjacent. Adjacency counts because an insertion has
    /// an empty span and diff3 and Myers may anchor it one line apart.
    fn touches(&self, other: &BaseSpan) -> bool {
        self.start <= other.end && other.start <= self.end
    }
}

/// Base spans of diff3 conflict regions (`base_start` is 1-based).
pub fn conflict_spans(regions: &[ConflictRegion]) -> Vec<BaseSpan> {
    regions
        .iter()
        .map(|r| {
            let start = r.base_start.saturating_sub(1);
            BaseSpan {
                start,
                end: start + r.base_lines.len(),
            }
        })
        .collect()
}

fn split_lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.lines().collect()
    }
}

/// One changed region of an edit script: old lines removed, new lines inserted.
struct Hunk {
    old_span: BaseSpan,
    deleted: Vec<usize>,
    inserted: Vec<usize>,
}

fn hunks(old: &[&str], new: &[&str]) -> Vec<Hunk> {
    let ops = diff_ops(old, new);
    let mut out = Vec::new();
    let mut old_pos = 0;
    let mut i = 0;
    while i < ops.len() {
        if let EditOp::Equal(o, _) = ops[i] {
            old_pos = o + 1;
            i += 1;
            continue;
        }
        let mut hunk = Hunk {
            old_span: BaseSpan {
                start: old_pos,
                end: old_pos,
            },
            deleted: Vec::new(),
            inserted: Vec::new(),
        };
        while i < ops.len() {
            match ops[i] {
                EditOp::Equal(..) => break,
                EditOp::Delete(o) => {
                    hunk.deleted.push(o);
                    hunk.old_span.end = o + 1;
                }
                EditOp::Insert(n) => hunk.inserted.push(n),
            }
            i += 1;
        }
        out.push(hunk);
    }
    out
}

/// For each `side` line, whether aligning `side` to `merged` drops it.
fn dropped(side: &[&str], merged: &[&str]) -> Vec<bool> {
    let mut gone = vec![false; side.len()];
    for op in diff_ops(side, merged) {
        if let EditOp::Delete(o) = op {
            gone[o] = true;
        }
    }
    gone
}

/// Indices (0-based, ascending) of `side` lines that `side` added relative
/// to `base` and that `merged` lost, excluding additions whose base range a
/// reported conflict covers.
pub fn lost_additions(base: &str, side: &str, merged: &str, covered: &[BaseSpan]) -> Vec<usize> {
    if side == merged {
        return Vec::new();
    }
    let (b, s, m) = (split_lines(base), split_lines(side), split_lines(merged));
    let gone = dropped(&s, &m);
    let mut candidates = Vec::new();
    for hunk in hunks(&b, &s) {
        if covered.iter().any(|c| c.touches(&hunk.old_span)) {
            continue;
        }
        candidates.extend(hunk.inserted.into_iter().filter(|&j| gone[j]));
    }
    content_gone(candidates, &s, &counts(m.iter().copied()))
}

fn counts<'a>(lines: impl IntoIterator<Item = &'a str>) -> LineCounts<'a> {
    let mut out = LineCounts::default();
    for l in lines {
        *out.entry(l).or_insert(0) += 1;
    }
    out
}

/// Finding 53: a line survives if its content is still in the output, at
/// any position (a moved block is not a loss). Of the `candidates` (indices
/// into `src` that the positional alignment dropped), keep only as many per
/// content as the output is short of: `count(src) - count(output)`, the
/// later occurrences first counted as surviving. Ascending.
fn content_gone(candidates: Vec<usize>, src: &[&str], out: &LineCounts<'_>) -> Vec<usize> {
    if candidates.is_empty() {
        return candidates;
    }
    let src_counts = counts(src.iter().copied());
    let mut deficit: LineCounts<'_> = src_counts
        .iter()
        .map(|(&l, &n)| (l, n.saturating_sub(out.get(l).copied().unwrap_or(0))))
        .collect();
    let mut lost: Vec<usize> = candidates
        .into_iter()
        .filter(|&i| match deficit.get_mut(src[i]) {
            Some(d) if *d > 0 => {
                *d -= 1;
                true
            }
            _ => false,
        })
        .collect();
    lost.sort_unstable();
    lost
}

/// 1-based inclusive ranges from ascending 0-based indices.
fn to_ranges(idx: &[usize]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &i in idx {
        match out.last_mut() {
            Some((_, end)) if *end == i => *end = i + 1,
            _ => out.push((i + 1, i + 1)),
        }
    }
    out
}

fn loss(kind: LossKind, spec: &str, path: &str, text: &str, idx: &[usize]) -> SurvivalLoss {
    let lines = split_lines(text);
    SurvivalLoss {
        kind,
        spec: spec.to_string(),
        path: path.to_string(),
        ranges: to_ranges(idx),
        lines: idx.iter().map(|&i| lines[i].to_string()).collect(),
        foreign: Vec::new(),
    }
}

/// Merge survival for one file. `sides` are `(spec, content)` pairs, each
/// spec's own version of the file; `covered` are the base spans of
/// conflicts the merge reported.
pub fn merge_losses(
    path: &str,
    base: &str,
    sides: &[(String, String)],
    merged: &str,
    covered: &[BaseSpan],
) -> Vec<SurvivalLoss> {
    sides
        .iter()
        .filter_map(|(spec, side)| {
            let idx = lost_additions(base, side, merged, covered);
            (!idx.is_empty()).then(|| loss(LossKind::Merge, spec, path, side, &idx))
        })
        .collect()
}

/// Lines a seal removed on purpose: in its recorded base (`old`), not in
/// what it recorded (`new`). The informed-removal rule (CC, decision on
/// finding 56): a removal is intentional if and only if the removing seal's
/// own recorded base contained the line.
///
/// Counted per copy: a line the seal kept one copy of but removed another
/// (common text like `None` or `} else {`) counts once per removed copy.
pub fn informed_removals<'a>(old: &'a str, new: &str) -> LineCounts<'a> {
    let kept = counts(new.lines());
    counts(old.lines())
        .into_iter()
        .filter_map(|(l, n)| {
            let gone = n.saturating_sub(kept.get(l).copied().unwrap_or(0));
            (gone > 0).then_some((l, gone))
        })
        .collect()
}

/// [`merge_losses`] that accepts informed removals: a side's addition the
/// merge dropped is not a loss when it is in `excused[spec]`, the lines a
/// later seal outside that spec removed while its recorded base held them
/// (see [`informed_removals`]; the caller picks the seals). Concurrent
/// edits (a removing seal whose base never held the line) are still
/// losses, whichever side the merge kept.
pub fn merge_losses_informed(
    path: &str,
    base: &str,
    sides: &[(String, String)],
    excused: &HashMap<String, HashMap<String, usize>>,
    merged: &str,
    covered: &[BaseSpan],
) -> Vec<SurvivalLoss> {
    sides
        .iter()
        .filter_map(|(spec, side)| {
            let lines = split_lines(side);
            let mut ok = excused.get(spec).cloned().unwrap_or_default();
            let idx: Vec<usize> = lost_additions(base, side, merged, covered)
                .into_iter()
                .filter(|&i| match ok.get_mut(lines[i]) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        false
                    }
                    _ => true,
                })
                .collect();
            (!idx.is_empty()).then(|| loss(LossKind::Merge, spec, path, side, &idx))
        })
        .collect()
}

/// Does a file a seal recorded as its "before" (`before`) already contain
/// `version`'s edits relative to `base`? True when every line `version`
/// added is in `before`, and every base line `version` removed is gone
/// from `before` as often. Used for descent (finding 62): a spec whose
/// seal started from another spec's version continues it.
pub fn contains_edits(base: &str, version: &str, before: &str) -> bool {
    if version == before {
        return true;
    }
    if !lost_additions(base, version, before, &[]).is_empty() {
        return false;
    }
    let have = counts(before.lines());
    let kept = counts(version.lines());
    informed_removals(base, version)
        .keys()
        .all(|l| have.get(l).copied().unwrap_or(0) <= kept.get(l).copied().unwrap_or(0))
}

/// The dual of merge survival (finding 62): every later deletion survives.
/// For each `(removing spec, ancestor version, descendant version)`, a line
/// the descendant removed from the ancestor it continued must not be in the
/// merge output, beyond the copies the descendant kept and the copies other
/// merged sides added relative to `base`. `sides` are the versions that took
/// part in the merge (superseded ancestors excluded); the remover's own
/// entry is ignored.
/// Excess copies are reported at their positions in `merged`.
pub fn resurrections(
    path: &str,
    base: &str,
    sides: &[(String, String)],
    descents: &[(String, String, String)],
    merged: &str,
) -> Vec<SurvivalLoss> {
    let out_lines = split_lines(merged);
    let in_merged = counts(out_lines.iter().copied());
    let in_base = counts(base.lines());
    let mut found = Vec::new();
    for (remover, ancestor, descendant) in descents {
        let removed = informed_removals(ancestor, descendant);
        let kept = counts(descendant.lines());
        let mut excess: LineCounts<'_> = LineCounts::default();
        for (line, _) in removed {
            let others: usize = sides
                .iter()
                .filter(|(s, _)| s != remover)
                .map(|(_, t)| {
                    let n = t.lines().filter(|l| *l == line).count();
                    n.saturating_sub(in_base.get(line).copied().unwrap_or(0))
                })
                .sum();
            let allowed = kept.get(line).copied().unwrap_or(0) + others;
            let have = in_merged.get(line).copied().unwrap_or(0);
            if have > allowed {
                excess.insert(line, have - allowed);
            }
        }
        if excess.is_empty() {
            continue;
        }
        // Report the last copies in the output (the earlier ones are allowed).
        let mut idx: Vec<usize> = Vec::new();
        for (i, l) in out_lines.iter().enumerate().rev() {
            if let Some(n) = excess.get_mut(l) {
                if *n > 0 {
                    *n -= 1;
                    idx.push(i);
                }
            }
        }
        idx.sort_unstable();
        found.push(loss(LossKind::Resurrected, remover, path, merged, &idx));
    }
    found
}

/// Lines `version` added relative to `base`: `(0-based index in version, text)`.
pub fn additions<'a>(base: &str, version: &'a str) -> Vec<(usize, &'a str)> {
    // Finding 308: one full run asked for the same (base, version) pair
    // again for 38% of its calls; the answer is kept by content.
    let key = AdditionsKey::of(base, version);
    if let Some(hit) = ADDITIONS.with(|m| m.borrow_mut().get(&key)) {
        return hit
            .iter()
            .map(|&(j, s, e)| (j as usize, &version[s as usize..e as usize]))
            .collect();
    }
    let (b, v) = (split_lines(base), split_lines(version));
    let out: Vec<(usize, &'a str)> = hunks(&b, &v)
        .into_iter()
        .flat_map(|h| h.inserted)
        .map(|j| (j, v[j]))
        .collect();
    let start = version.as_ptr() as usize;
    let spans: Vec<(u32, u32, u32)> = out
        .iter()
        .map(|&(j, l)| {
            let s = l.as_ptr() as usize - start;
            (j as u32, s as u32, (s + l.len()) as u32)
        })
        .collect();
    // Versions past 4 GiB do not fit the spans; they are not kept.
    if version.len() <= u32::MAX as usize {
        ADDITIONS.with(|m| m.borrow_mut().put(key, spans));
    }
    out
}

/// Finding 308: the [`additions`] memo's key: both texts by BLAKE3, so
/// two different pairs cannot share an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AdditionsKey([u8; 32], [u8; 32]);

impl AdditionsKey {
    fn of(base: &str, version: &str) -> Self {
        Self(
            *blake3::hash(base.as_bytes()).as_bytes(),
            *blake3::hash(version.as_bytes()).as_bytes(),
        )
    }
}

/// The most the [`additions`] memo holds, in bytes of kept answers (CC's
/// bound: a store of many large versions must not turn it into a memory
/// regression). Least recently used answers go first.
const ADDITIONS_CAP_BYTES: usize = 64 * 1024 * 1024;

/// A bounded least recently used map from a pair to its additions, kept
/// as (index, start, end) spans into the version.
#[derive(Default)]
struct AdditionsMemo {
    map: HashMap<AdditionsKey, (std::rc::Rc<Vec<(u32, u32, u32)>>, u64)>,
    bytes: usize,
    tick: u64,
    cap: usize,
}

impl AdditionsMemo {
    fn entry_bytes(spans: &[(u32, u32, u32)]) -> usize {
        std::mem::size_of_val(spans) + 96
    }

    fn get(&mut self, key: &AdditionsKey) -> Option<std::rc::Rc<Vec<(u32, u32, u32)>>> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(key).map(|(v, t)| {
            *t = tick;
            v.clone()
        })
    }

    fn put(&mut self, key: AdditionsKey, spans: Vec<(u32, u32, u32)>) {
        let cap = if self.cap == 0 {
            ADDITIONS_CAP_BYTES
        } else {
            self.cap
        };
        let size = Self::entry_bytes(&spans);
        if size > cap {
            return;
        }
        while self.bytes + size > cap {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some((v, _)) = self.map.remove(&oldest) {
                self.bytes -= Self::entry_bytes(&v);
            }
        }
        self.tick += 1;
        self.bytes += size;
        if let Some((old, _)) = self.map.insert(key, (std::rc::Rc::new(spans), self.tick)) {
            self.bytes -= Self::entry_bytes(&old);
        }
    }
}

thread_local! {
    static ADDITIONS: std::cell::RefCell<AdditionsMemo> = Default::default();
}

/// The latest of an earlier spec's seals of a file that a later version
/// saw (finding 62, per-seal anchor; Aubs's refinement of option c).
///
/// `versions` are the earlier spec's sealed versions of the file, oldest
/// first, with `first_old` the file before its first seal. Seal `k` was seen
/// when `later` keeps at least one line seal `k` added (relative to the
/// version before it); a seal that added nothing is seen when `later` also
/// lacks what it removed. The anchor is the latest seen seal: the later
/// version's effective base. `None`: it saw none of them.
///
/// "Kept at least one line", not "kept all": a later version that removed
/// one of a seal's lines on purpose still saw that seal (Bri's fixture).
/// Only distinctive lines count: non-blank, and in neither the merge `base`
/// nor the file before that seal (a rewrite that restores base text says
/// nothing about which version was copied).
///
/// Finding 115 (the 105 rule, [`saw_addition_in`] clause 2, anchored): a
/// seal that replaced lines was also seen when `later` already carries an
/// earlier anchored seal of the same spec and lacks every non-blank line
/// this seal replaced, each of them that spec's own content (in the
/// anchored version, not in the base). This is the sprint 4 shape: a
/// descendant that deleted the block a seal had relabelled carries none of
/// the relabel's lines, and lacks the lines it replaced. Without an anchor,
/// or when a replaced line is base text, absence is no evidence: a stale
/// rewrite of the same lines lacks them too, and still conflicts.
pub fn anchor_seal(base: &str, first_old: &str, versions: &[&str], later: &str) -> Option<usize> {
    let have = counts(later.lines());
    let in_base = counts(base.lines());
    let mut anchor: Option<usize> = None;
    let mut prev = first_old;
    for (k, v) in versions.iter().enumerate() {
        let adds = additions(prev, v);
        let ancestor = anchor.map(|a| counts(versions[a].lines()));
        // A replaced line is evidence only when it was the other spec's own
        // content that `later` demonstrably carried: in the anchored seal's
        // version and not in the base. A base line (or one `later` never
        // had) says nothing by being absent: a stale rewrite of the same
        // base line lacks it too (Bri's 115 negative).
        let held = |l: &str| {
            !in_base.contains_key(l) && ancestor.as_ref().is_some_and(|c| c.contains_key(l))
        };
        let seen = if adds.is_empty() {
            let kept = counts(v.lines());
            let removed = informed_removals(prev, v);
            !removed.is_empty()
                && removed
                    .keys()
                    .all(|l| have.get(l).copied().unwrap_or(0) <= kept.get(l).copied().unwrap_or(0))
        } else {
            // Only distinctive lines are evidence: not blank, and not text
            // the file already had before this seal (a blank line or a
            // repeated `}` says nothing about which version was copied).
            // A seal with no distinctive line is undecidable: not seen,
            // which keeps its work.
            let before = counts(prev.lines());
            let kept_one = adds.iter().any(|(_, l)| {
                !l.trim().is_empty()
                    && !before.contains_key(l)
                    && !in_base.contains_key(l)
                    && have.contains_key(l)
            });
            kept_one || {
                let kept = counts(v.lines());
                let replaced: Vec<&str> = informed_removals(prev, v)
                    .into_keys()
                    .filter(|l| !l.trim().is_empty())
                    .collect();
                !replaced.is_empty()
                    && replaced.iter().all(|l| {
                        held(l)
                            && have.get(l).copied().unwrap_or(0)
                                <= kept.get(l).copied().unwrap_or(0)
                    })
            }
        };
        if seen {
            anchor = Some(k);
        }
        prev = v;
    }
    anchor
}

/// One own seal of a file, precomputed for [`saw_addition`]: the
/// distinctive lines it added, the lines it removed (non-blank), and the
/// line counts of what it sealed.
#[derive(Debug, Clone)]
pub struct SealStep<'a> {
    pub adds: HashSet<&'a str>,
    pub removed: Vec<&'a str>,
    pub kept: LineCounts<'a>,
    /// Every other distinctive line of the sealed version (not blank, not
    /// in the path's genesis, not added by this step): what else had
    /// entered the file by then.
    pub others: Vec<&'a str>,
}

impl<'a> SealStep<'a> {
    /// `steps`: the spec's own seals of the file as `(its previous own
    /// version, what it sealed)`, oldest first. `genesis`: the path's
    /// earliest known version, for [`Self::others`] (`None`: `in_base`).
    pub fn all(
        steps: &[(&'a str, &'a str)],
        in_base: &HashSet<&str>,
        genesis: Option<&HashSet<&str>>,
    ) -> Vec<Self> {
        note_step_build();
        let genesis = genesis.unwrap_or(in_base);
        steps
            .iter()
            .map(|(prev, new)| {
                let before = counts(prev.lines());
                Self::one(new, &before, counts(new.lines()), in_base, genesis)
            })
            .collect()
    }

    /// [`Self::all`] with each step's line counts already known (finding
    /// 214): `before[k]` counts `steps[k].0`, `kept[k]` counts `steps[k].1`.
    /// The survival audit holds them per event, so they are not counted
    /// again. Same result as [`Self::all`].
    pub fn all_with_counts(
        steps: &[(&'a str, &'a str)],
        before: &[&LineCounts<'a>],
        kept: &[&LineCounts<'a>],
        in_base: &HashSet<&str>,
        genesis: Option<&HashSet<&str>>,
    ) -> Vec<Self> {
        note_step_build();
        let genesis = genesis.unwrap_or(in_base);
        steps
            .iter()
            .zip(before.iter().zip(kept))
            .map(|((_, new), (b, k))| Self::one(new, b, (*k).clone(), in_base, genesis))
            .collect()
    }

    /// One step from its sealed text and the line counts of both sides.
    fn one(
        new: &'a str,
        before: &LineCounts<'a>,
        kept: LineCounts<'a>,
        in_base: &HashSet<&str>,
        genesis: &HashSet<&str>,
    ) -> Self {
        // The step's additions that `prev` never held. A line of `new` whose
        // text is nowhere in `prev` is an insertion in every edit script, and
        // an inserted line whose text `prev` held is filtered out anyway, so
        // no diff is needed (finding 214: it was the step's largest cost).
        let adds: HashSet<&'a str> = new
            .lines()
            .filter(|l| !l.trim().is_empty() && !before.contains_key(l) && !in_base.contains(l))
            .collect();
        let mut others: Vec<&'a str> = new
            .lines()
            .filter(|l| !l.trim().is_empty() && !genesis.contains(l) && !adds.contains(l))
            .collect();
        others.sort_unstable();
        others.dedup();
        // informed_removals(prev, new), from the counts already made.
        let removed = before
            .iter()
            .filter(|(l, n)| **n > kept.get(*l).copied().unwrap_or(0) && !l.trim().is_empty())
            .map(|(l, _)| *l)
            .collect();
        Self {
            adds,
            others,
            removed,
            kept,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Finding 214: how many times this thread built a step list
    /// ([`SealStep::all`], [`SealStep::all_with_counts`]); tests pin one
    /// build per path per seal call.
    pub(crate) static STEP_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[inline]
fn note_step_build() {
    #[cfg(test)]
    STEP_BUILDS.with(|c| c.set(c.get() + 1));
}

/// [`saw_addition_in`] over one version, with each step's line independent
/// answers made once (finding 214): how many of its additions the version
/// keeps, and whether clause 2 or 3 holds. A line then costs one lookup
/// per step that added it.
struct StepsSeen<'s, 'a, 'h> {
    steps: &'s [SealStep<'a>],
    have: &'h LineCounts<'h>,
    memo: Vec<std::cell::OnceCell<(usize, bool)>>,
}

impl<'s, 'a, 'h> StepsSeen<'s, 'a, 'h> {
    fn new(steps: &'s [SealStep<'a>], have: &'h LineCounts<'h>) -> Self {
        Self {
            steps,
            have,
            memo: steps.iter().map(|_| std::cell::OnceCell::new()).collect(),
        }
    }

    /// Same answer as `saw_addition_in(have, line, steps)`.
    fn saw(&self, line: &str) -> bool {
        let have = self.have;
        let mut ours = false;
        for (i, step) in self.steps.iter().enumerate() {
            if !step.adds.contains(line) {
                continue;
            }
            ours = true;
            let (kept_adds, other_clause) = *self.memo[i].get_or_init(|| {
                let kept_adds = step.adds.iter().filter(|l| have.contains_key(*l)).count();
                let replaced = !step.removed.is_empty()
                    && step.removed.iter().all(|l| {
                        have.get(l).copied().unwrap_or(0) <= step.kept.get(l).copied().unwrap_or(0)
                    });
                let rest =
                    !step.others.is_empty() && step.others.iter().all(|l| have.contains_key(l));
                (kept_adds, replaced || rest)
            });
            // Clause 1: another of this step's additions is kept (`line` is
            // one of them, so it is left out of the count when kept).
            if kept_adds - usize::from(have.contains_key(line)) > 0 || other_clause {
                return true;
            }
        }
        !ours
    }
}

/// [`remover_saw`] for many removers of one path (finding 214): the own
/// steps are built once, and each remover's version is counted and diffed
/// once, not once per removed line.
pub struct RemoverCheck<'a, 'b> {
    steps: Vec<SealStep<'a>>,
    in_base: &'b HashSet<&'b str>,
}

impl<'a, 'b> RemoverCheck<'a, 'b> {
    /// `steps`, `in_base`, `genesis` as for [`remover_saw`].
    pub fn new(
        steps: &[(&'a str, &'a str)],
        in_base: &'b HashSet<&'b str>,
        genesis: &HashSet<&str>,
    ) -> Self {
        Self {
            steps: SealStep::all(steps, in_base, Some(genesis)),
            in_base,
        }
    }

    /// The informed removals of a seal that recorded `old -> new`
    /// ([`informed_removals`], per copy) whose remover saw the own seal that
    /// added the line: exactly the lines for which [`remover_saw`] holds.
    pub fn seen_removals<'o>(&self, old: &'o str, new: &str) -> Vec<(&'o str, usize)> {
        let removals = informed_removals(old, new);
        if removals.is_empty() {
            return Vec::new();
        }
        let have = counts(new.lines());
        let seen = StepsSeen::new(&self.steps, &have);
        let in_place: std::cell::OnceCell<HashSet<&'o str>> = std::cell::OnceCell::new();
        removals
            .into_iter()
            .filter(|(line, _)| {
                seen.saw(line)
                    || in_place
                        .get_or_init(|| {
                            let old_lines: HashSet<&str> = old.lines().collect();
                            replaced_in_place(old, new, |l| {
                                !l.trim().is_empty()
                                    && !old_lines.contains(l)
                                    && !self.in_base.contains(l)
                            })
                        })
                        .contains(line)
            })
            .collect()
    }
}

/// Finding 105: did `version` (another spec's sealed version) see the own
/// seal that added `line`? The anchor rule per seal: `steps` are the
/// spec's own seals of the file as `(its previous own version, what it
/// sealed)`, oldest first. A step that added `line` was seen when
/// `version` keeps another distinctive line that step added, or lacks
/// every line that step removed (it replaced them, and they are gone).
/// Third (CC, finding 69 shape): `version` keeps every other distinctive
/// line of that step's sealed version; a stale copy from before the seal
/// would lack whatever else had entered the file, a targeted removal keeps
/// it. A step that only inserted lines into a file with no other
/// distinctive line, none kept, is undecidable: not seen, which keeps its
/// work. `true` when no step added `line` (not ours).
pub fn saw_addition(
    version: &str,
    line: &str,
    steps: &[(&str, &str)],
    in_base: &HashSet<&str>,
) -> bool {
    saw_addition_in(
        &counts(version.lines()),
        line,
        &SealStep::all(steps, in_base, None),
    )
}

/// [`saw_addition`] with the path's earliest known version (`genesis`) for
/// the third clause, so lines that entered the file after genesis but
/// before the spec's first seal count as evidence.
pub fn saw_addition_since(
    version: &str,
    line: &str,
    steps: &[(&str, &str)],
    in_base: &HashSet<&str>,
    genesis: &HashSet<&str>,
) -> bool {
    saw_addition_in(
        &counts(version.lines()),
        line,
        &SealStep::all(steps, in_base, Some(genesis)),
    )
}

/// [`saw_addition`] over precomputed steps and the version's line counts.
pub fn saw_addition_in(have: &LineCounts<'_>, line: &str, steps: &[SealStep<'_>]) -> bool {
    let mut ours = false;
    for step in steps.iter().filter(|s| s.adds.contains(line)) {
        ours = true;
        if step.adds.iter().any(|l| *l != line && have.contains_key(l)) {
            return true;
        }
        if !step.removed.is_empty()
            && step.removed.iter().all(|l| {
                have.get(l).copied().unwrap_or(0) <= step.kept.get(l).copied().unwrap_or(0)
            })
        {
            return true;
        }
        if !step.others.is_empty() && step.others.iter().all(|l| have.contains_key(l)) {
            return true;
        }
    }
    !ours
}

/// Lines of `old` that `new` replaced in place with new text: each hunk
/// of the edit that deletes lines and inserts at least one line for which
/// `is_new_text` holds (never seen in the file before). A remover that
/// rewrote a line in place saw it; a stale copy puts old text, or
/// nothing, where the line was (finding 105).
pub fn replaced_in_place<'a>(
    old: &'a str,
    new: &str,
    is_new_text: impl Fn(&str) -> bool,
) -> HashSet<&'a str> {
    let (o, n) = (split_lines(old), split_lines(new));
    let mut out = HashSet::new();
    for h in hunks(&o, &n) {
        if !h.deleted.is_empty() && h.inserted.iter().any(|&j| is_new_text(n[j])) {
            out.extend(h.deleted.iter().map(|&i| o[i]));
        }
    }
    out
}

/// Did a seal of another spec that recorded `old -> new` see the own seal
/// that added `line`? The seal-time allowance's single entry point (finding
/// 105): [`saw_addition_since`] (all three clauses, with `genesis` the
/// path's earliest known version), or it replaced the line in place with
/// text new to the file (not in `old`, not in `in_base`).
pub fn remover_saw(
    old: &str,
    new: &str,
    line: &str,
    steps: &[(&str, &str)],
    in_base: &HashSet<&str>,
    genesis: &HashSet<&str>,
) -> bool {
    let old_lines: HashSet<&str> = old.lines().collect();
    saw_addition_since(new, line, steps, in_base, genesis)
        || replaced_in_place(old, new, |l| {
            !l.trim().is_empty() && !old_lines.contains(l) && !in_base.contains(l)
        })
        .contains(line)
}

/// A non-blocking convergence notice for the spec whose version did not
/// carry another spec's lines (finding 62). The merge kept them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvergenceNotice {
    pub path: String,
    /// The spec (and agent) whose version lacked the lines.
    pub spec: String,
    pub agent: String,
    /// The spec (and agent) that added them.
    pub added_by_spec: String,
    pub added_by_agent: String,
    /// 1-based ranges in the adding spec's latest version of the file.
    pub ranges: Vec<(usize, usize)>,
    pub lines: Vec<String>,
    /// The command that seals a deliberate removal.
    pub command: String,
    pub message: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl ConvergenceNotice {
    /// Build a notice for `idx` (0-based) lines of `added_version`.
    pub fn new(
        path: &str,
        (spec, agent): (&str, &str),
        (added_by_spec, added_by_agent): (&str, &str),
        added_version: &str,
        idx: &[usize],
    ) -> Self {
        let all = split_lines(added_version);
        let lines: Vec<String> = idx.iter().map(|&i| all[i].to_string()).collect();
        let ranges = to_ranges(idx);
        let label = ranges
            .iter()
            .map(|&(a, b)| {
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let command = format!(
            "writ seal --agent {agent} --spec {spec} --paths {path} -s \"remove lines kept by convergence\""
        );
        let shown: Vec<String> = lines
            .iter()
            .take(20)
            .map(|l| format!("\"{}\"", truncate(l, 120)))
            .collect();
        let more = lines.len().saturating_sub(20);
        let message = format!(
            "{path}: line(s) {label} added by spec '{added_by_spec}' (agent {added_by_agent}) were not in the version of spec '{spec}' and were kept: {}{}. If '{spec}' meant to remove them, remove them again and seal: {command}",
            shown.join(", "),
            if more > 0 { format!(" and {more} more") } else { String::new() },
        );
        Self {
            path: path.to_string(),
            spec: spec.to_string(),
            agent: agent.to_string(),
            added_by_spec: added_by_spec.to_string(),
            added_by_agent: added_by_agent.to_string(),
            ranges,
            lines,
            command,
            message,
            created_at: chrono::Utc::now(),
        }
    }
}

/// Indices (0-based) of lines `version` added relative to `base` that
/// `other` does not contain (by content, counting copies).
pub fn additions_missing_from(base: &str, version: &str, other: &str) -> Vec<usize> {
    let mut have = counts(other.lines());
    let mut out = Vec::new();
    for (i, l) in additions(base, version) {
        match have.get_mut(l) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(i),
        }
    }
    out
}

/// Own-line survival for one file a seal is about to record.
///
/// `own_base` is the file before the spec's first seal of it, `own_last`
/// the file at the spec's latest seal of it, `new` what this seal records
/// (empty for a deletion). A line the spec added (in `own_last`, not in
/// `own_base`) is lost when the hunk that removes it inserts nothing, or
/// only lines that are already in `own_base`: the spec's work reverts to
/// the base. A hunk that replaces it with new text is an edit, not a loss.
/// A removed line whose content is still in `new` or in `elsewhere` (the
/// other files this seal records) moved and is not a loss (finding 53).
///
/// Only the capture shape is a loss: `new` must also hold foreign content,
/// a line that is neither in `own_base` nor in any of `known` (every
/// version of the file this spec sealed, and the file as last sealed by
/// anyone). Lines another agent already sealed are known: capturing them
/// loses nothing of theirs (finding 56). Without foreign content the spec
/// is editing its own work, removals included, and passes.
///
/// Intentional cleanup is not a loss (finding 69, sprint 3 allowances):
/// (b) a removed line whose content is still in `new` or `elsewhere` moved
/// (finding 53, above); (c) a removed line whose un-marked form
/// ([`unmark`]: `#[ignore = ".."] fn t()` → `fn t()`, `"x",  # ignored` →
/// `"x",`) this same seal *adds* is an un-ignore. Merely lacking the marked
/// line is not enough: a stale rewrite that happens to lack it would pass as
/// cleanup, which is finding 42 again. A dropped *standalone* annotation
/// (`#[ignore = ".."]` on its own line, a decorator) is excused when the
/// code line it annotated is still in `new` and was this spec's own
/// addition: the spec un-ignores its own test. A stale rewrite from before
/// the spec's seal lacks that line too and stays refused; a marker the spec
/// put on a base line is its only work there and its loss is refused.
/// (a) cross-spec removals are passed in by the caller through
/// [`own_line_loss_excused`].
pub fn own_line_loss(
    spec: &str,
    path: &str,
    own_base: &str,
    own_last: &str,
    known: &[&str],
    new: &str,
    elsewhere: &[&str],
) -> Option<SurvivalLoss> {
    own_line_loss_excused(
        spec,
        path,
        own_base,
        own_last,
        known,
        new,
        elsewhere,
        &HashMap::new(),
    )
}

/// [`own_line_loss`] with allowance (a), finding 69: `excused` counts, per
/// line content, the copies that seals of *other* specs already removed on
/// purpose (their recorded base held the line, see [`informed_removals`])
/// and that postdate this spec's latest seal of the path or belong to a
/// committed spec. A lost line is consumed from `excused` per copy; what
/// remains is the loss.
#[allow(clippy::too_many_arguments)]
pub fn own_line_loss_excused(
    spec: &str,
    path: &str,
    own_base: &str,
    own_last: &str,
    known: &[&str],
    new: &str,
    elsewhere: &[&str],
    excused: &HashMap<String, usize>,
) -> Option<SurvivalLoss> {
    if own_last == new {
        return None;
    }
    let (b, last, n) = (
        split_lines(own_base),
        split_lines(own_last),
        split_lines(new),
    );
    let known: HashSet<&str> = b
        .iter()
        .copied()
        .chain(last.iter().copied())
        .chain(known.iter().flat_map(|t| t.lines()))
        .collect();
    let mut seen = HashSet::new();
    let foreign: Vec<String> = n
        .iter()
        .copied()
        .filter(|l| !known.contains(l) && seen.insert(*l))
        .take(MAX_FOREIGN_SHOWN)
        .map(String::from)
        .collect();
    if foreign.is_empty() {
        return None;
    }
    let own: HashSet<usize> = hunks(&b, &last)
        .into_iter()
        .flat_map(|h| h.inserted)
        .collect();
    if own.is_empty() {
        return None;
    }
    let base_lines: HashSet<&str> = b.iter().copied().collect();
    let mut candidates: Vec<usize> = Vec::new();
    // Lines this seal adds relative to the spec's last version, per copy:
    // the evidence for allowance (c).
    let mut added_now: LineCounts<'_> = LineCounts::default();
    for hunk in hunks(&last, &n) {
        for &j in &hunk.inserted {
            *added_now.entry(n[j]).or_insert(0) += 1;
        }
        let reverts = hunk.inserted.iter().all(|&j| base_lines.contains(n[j]));
        if reverts {
            candidates.extend(hunk.deleted.iter().copied().filter(|i| own.contains(i)));
        }
    }
    // (c) Un-ignore: the removed line's un-marked form is added by this
    // seal; or the removed line is a standalone annotation whose annotated
    // code line is still here and was this spec's own addition.
    let in_new = counts(n.iter().copied());
    candidates.retain(|&i| {
        if is_standalone_annotation(last[i]) {
            return match annotated_line(&last, i) {
                Some(code) => !(own.contains(&code) && in_new.contains_key(last[code])),
                None => true,
            };
        }
        let Some(unmarked) = unmark(last[i]) else {
            return true;
        };
        match added_now.get_mut(unmarked.as_str()) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        }
    });
    let pool = counts(
        n.iter()
            .copied()
            .chain(elsewhere.iter().flat_map(|t| t.lines())),
    );
    // (b) Moved content survives (finding 53).
    let mut lost = content_gone(candidates, &last, &pool);
    // (a) Removals other specs already sealed on purpose.
    if !excused.is_empty() {
        let mut left = excused.clone();
        lost.retain(|&i| match left.get_mut(last[i]) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        });
    }
    (!lost.is_empty()).then(|| SurvivalLoss {
        foreign,
        ..loss(LossKind::OwnLines, spec, path, own_last, &lost)
    })
}

/// The un-marked form of an annotated line (allowance (c), finding 69).
///
/// Strips exactly one annotation: a leading attribute or decorator
/// (`#[ignore = "reason"]`, `@pytest.mark.skip(...)`) followed by code on
/// the same line, or a trailing comment (`# ...`, `// ...`, `/* ... */`)
/// after code. Indentation is kept. `None` when the line carries no
/// annotation, or is nothing but one: a standalone `#[ignore]` line has no
/// un-marked form, so dropping it is never excused by this rule.
pub fn unmark(line: &str) -> Option<String> {
    let trimmed = line.trim_end();
    let body = trimmed.trim_start();
    let indent = &trimmed[..trimmed.len() - body.len()];
    if let Some(rest) = strip_leading_annotation(body) {
        let rest = rest.trim_start();
        return (!rest.is_empty()).then(|| format!("{indent}{rest}"));
    }
    let code = strip_trailing_comment(body)?.trim_end();
    (!code.is_empty() && code != body).then(|| format!("{indent}{code}"))
}

/// A line that is nothing but one attribute or decorator: `#[ignore]`,
/// `#[ignore = "reason"]`, `@pytest.mark.skip(reason="x")`, `@skip`.
pub fn is_standalone_annotation(line: &str) -> bool {
    let body = line.trim();
    match strip_leading_annotation(body) {
        Some(rest) => rest.trim().is_empty(),
        // `@skip` alone: no whitespace follows, so the strip refuses it.
        None => {
            body.starts_with('@')
                && body.len() > 1
                && body[1..]
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        }
    }
}

/// Index in `lines` of the code line the standalone annotation at `i`
/// applies to: the next line that is not itself a standalone annotation,
/// if it is not blank.
fn annotated_line(lines: &[&str], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < lines.len() && is_standalone_annotation(lines[j]) {
        j += 1;
    }
    (j < lines.len() && !lines[j].trim().is_empty()).then_some(j)
}

/// `#[...]` or `@name(.name)*(...)?` at the start of `body`; the rest after it.
fn strip_leading_annotation(body: &str) -> Option<&str> {
    if let Some(after) = body.strip_prefix("#[") {
        let end = matching_close(after, '[', ']')?;
        return Some(&after[end + 1..]);
    }
    let after = body.strip_prefix('@')?;
    let name_len = after
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .unwrap_or(after.len());
    if name_len == 0 {
        return None;
    }
    let rest = &after[name_len..];
    if let Some(args) = rest.strip_prefix('(') {
        let end = matching_close(args, '(', ')')?;
        return Some(&args[end + 1..]);
    }
    // A decorator without arguments must be followed by whitespace, not
    // more code glued to it (an email address, a Razor directive).
    rest.starts_with(char::is_whitespace).then_some(rest)
}

/// Index in `s` of the close that balances one already-open `open`,
/// skipping quoted strings.
fn matching_close(s: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// `body` without a trailing `# ...`, `// ...` or `/* ... */` comment that
/// follows code and whitespace; `None` when there is no such comment.
fn strip_trailing_comment(body: &str) -> Option<&str> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut prev_ws = false;
    let bytes = body.as_bytes();
    for (i, c) in body.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            prev_ws = false;
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
        } else if prev_ws && i > 0 {
            let starts_comment = c == '#'
                || (c == '/' && matches!(bytes.get(i + 1), Some(b'/')))
                || (c == '/' && matches!(bytes.get(i + 1), Some(b'*')) && body.ends_with("*/"));
            if starts_comment {
                return Some(&body[..i]);
            }
        }
        prev_ws = c.is_whitespace();
    }
    None
}

/// A spec's own view of one path across its seal chain.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnVersion {
    /// Content hash before the spec's first seal of the path (None: new file).
    pub first_old: Option<String>,
    /// Content hash at the spec's latest seal of the path (None: deleted).
    pub last_new: Option<String>,
    /// Every content hash the spec sealed for the path, oldest first.
    pub sealed: Vec<String>,
    /// Each seal's recorded `(old_hash, new_hash)` for the path, oldest first.
    pub changes: Vec<(Option<String>, Option<String>)>,
    /// When each of [`Self::changes`] was sealed.
    pub times: Vec<chrono::DateTime<chrono::Utc>>,
    /// Which agent sealed each of [`Self::changes`].
    pub agents: Vec<String>,
}

/// Per path, the spec's first and latest sealed versions, from its seals'
/// own change records (oldest first), never from the seal trees, which
/// snapshot every spec's files.
pub fn own_versions<'a>(seals: impl IntoIterator<Item = &'a Seal>) -> HashMap<String, OwnVersion> {
    let mut out: HashMap<String, OwnVersion> = HashMap::new();
    for seal in seals {
        for change in &seal.changes {
            let new = match change.change_type {
                ChangeType::Deleted => None,
                _ => change.new_hash.clone(),
            };
            let v = out
                .entry(change.path.clone())
                .or_insert_with(|| OwnVersion {
                    first_old: change.old_hash.clone(),
                    ..OwnVersion::default()
                });
            v.last_new = new.clone();
            v.changes.push((change.old_hash.clone(), new.clone()));
            v.times.push(seal.timestamp);
            v.agents.push(seal.agent.id.clone());
            v.sealed.extend(new);
        }
    }
    out
}

// ── Survival audit (the survival tier of `writ doctor`) ───────────────

/// What the sealed additions are checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Against {
    /// The files on disk.
    WorkingTree,
    /// The files at git HEAD (needs the `bridge` feature and a repository).
    /// Specs not yet committed are listed in `not_committed`, not audited.
    Head,
    /// Per spec: committed specs against HEAD, the rest against the
    /// working tree (the survival tier on demand and on watch).
    Auto,
    /// The tree `writ finish` will commit: the staged sealed content where
    /// it stages a path, HEAD elsewhere ([`audit_finish`]).
    FinishTree,
}

/// A sealed addition the target lacks with no evidence it was meant to go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LostLine {
    /// 1-based line in the version of the file that held it: the spec's
    /// last sealed version, or for a line its own overridden seal removed,
    /// the version before that seal.
    pub line: usize,
    pub text: String,
    /// The spec's seal that added the line.
    pub added_by: String,
    /// The spec's own seal that removed the line under `--allow-removals`
    /// or `--force` (finding 42 variant B), if that is how it went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_by: Option<String>,
    /// Finding 271: the line was judged against the survival anchor because
    /// gc archived its spec's seals; `added_by` is the spec's newest gc
    /// archived seal and this is how many more of its seals gc archived.
    /// A `line` of 0 means the anchor's blob could not be read, so the text
    /// is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc_more: Option<usize>,
}

/// Why a missing addition is not a loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupersededBy {
    /// Ruling 177: the same seal that removed it from this path added it
    /// to another path it sealed: a move, not a loss.
    MovedInSeal,
    /// A later seal removed it while its recorded base held it
    /// ([`informed_removals`]).
    InformedRemoval,
    /// A later seal of a spec since committed to git recorded the file
    /// without it (finding 77: a finish accepted that version).
    CommittedSpec,
    /// The spec's own seal removed it under `--allow-removals` naming the
    /// path, or `--force`: refused first, then overridden on the record
    /// (CC decision C, sprint 4).
    OwnOverride,
}

/// A spec's own line its own overridden seal removed, where that seal
/// recorded another spec's sealed content in its place: the override
/// captured another spec's version under this spec's name (the finding 42
/// variant B signature). A yellow finding, never a block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedLine {
    pub line: usize,
    pub text: String,
    /// The spec's seal that added the line.
    pub added_by: String,
    /// The spec's own overridden seal that removed it.
    pub removed_by: String,
    /// The other spec, and its seal, whose sealed content the override
    /// recorded.
    pub other_spec: String,
    pub other_seal: String,
    /// Ruling 177: some of the override's removed lines reappeared in
    /// another path of the same seal (not all: then it is a move).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<OverrideMove>,
}

/// A sealed addition the target lacks because a later seal replaced it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupersededLine {
    pub line: usize,
    pub text: String,
    pub by_seal: String,
    pub by_spec: Option<String>,
    pub reason: SupersededBy,
}

/// Why a file's additions were not line-checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileAuditStatus {
    /// Every distinctive addition was checked.
    Checked,
    /// The spec's last seal deleted the file, and the target lacks it too.
    DeletedAsSealed,
    /// The spec's last seal deleted the file, but the target still has it
    /// and no later seal wrote it again.
    DeletedButPresent,
    /// The spec's last seal deleted the file and a later seal wrote it
    /// again: superseded.
    RecreatedLater,
    /// The sealed content is binary.
    Binary,
    /// The sealed blob is missing from the store.
    Unreadable,
    /// Against HEAD: the target lacks the file because git ignores its
    /// path, so no finish can commit it. Reported, not a merge loss.
    IgnoredByGit,
    /// Like [`Self::IgnoredByGit`], and writ's own ignore rules cover the
    /// path too (finding 111): an info note, never a finding.
    IgnoredByGitAndWrit,
    /// A later seal (any spec) deleted the whole file and the target lacks
    /// it: an explicit act, superseding the spec's additions.
    DeletedLater,
}

/// Survival of one spec's additions to one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSurvival {
    pub path: String,
    /// The spec's last seal of the path.
    pub seal_id: String,
    pub status: FileAuditStatus,
    /// Distinctive added lines checked.
    pub checked: usize,
    /// Added lines skipped as non-distinctive (blank, or text the file
    /// already had before the spec): they say nothing about survival.
    #[serde(default)]
    pub skipped: usize,
    /// Finding 221: the non-blank skipped lines by where they were first
    /// sealed: a spec id, or "" for text the file held before the spec.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub earlier: std::collections::BTreeMap<String, usize>,
    pub lost: Vec<LostLine>,
    pub superseded: Vec<SupersededLine>,
    /// Own lines an own override replaced with another spec's content.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub captured: Vec<CapturedLine>,
    /// Finding 260: the target lines this verdict relied on being
    /// present (line hash, copies needed). A later target that still holds
    /// every one of them gives the same verdict (lost can only shrink).
    #[serde(skip)]
    pub relied: Vec<(u64, usize)>,
}

/// Finding 260: a line's 64 bit key in the survival anchor (the first 8
/// bytes of its BLAKE3).
pub fn line_key(l: &str) -> u64 {
    let h = blake3::hash(l.as_bytes());
    u64::from_le_bytes(h.as_bytes()[..8].try_into().unwrap())
}

/// Survival of one spec's sealed additions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecSurvival {
    pub spec_id: String,
    pub files: Vec<FileSurvival>,
    pub checked: usize,
    pub lost: usize,
    pub superseded: usize,
}

/// Result of [`audit`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub against: Against,
    pub specs: Vec<SpecSurvival>,
    pub checked: usize,
    pub lost: usize,
    pub superseded: usize,
    #[serde(default)]
    pub skipped: usize,
    /// Against HEAD: specs not audited because they are not committed
    /// (their work is not meant to be in HEAD yet).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_committed: Vec<String>,
    pub elapsed_ms: u64,
}

impl AuditReport {
    /// No sealed addition is missing without evidence it was replaced.
    pub fn is_green(&self) -> bool {
        self.lost == 0 && self.deleted_but_present().next().is_none()
    }

    /// `(spec, file)` pairs whose sealed deletion did not hold.
    pub fn deleted_but_present(&self) -> impl Iterator<Item = (&str, &FileSurvival)> {
        self.specs.iter().flat_map(|s| {
            s.files
                .iter()
                .filter(|f| f.status == FileAuditStatus::DeletedButPresent)
                .map(move |f| (s.spec_id.as_str(), f))
        })
    }

    /// Every lost line: `(spec, file, line)`.
    pub fn lost_lines(&self) -> impl Iterator<Item = (&str, &str, &LostLine)> {
        self.specs.iter().flat_map(|s| {
            s.files.iter().flat_map(move |f| {
                f.lost
                    .iter()
                    .map(move |l| (s.spec_id.as_str(), f.path.as_str(), l))
            })
        })
    }
}

/// One seal's change to one path, texts loaded.
struct PathEvent<'a> {
    seal: &'a Seal,
    old: Option<std::rc::Rc<str>>,
    /// Empty for a deletion.
    new: std::rc::Rc<str>,
    deleted: bool,
}

/// Per-path data derived from its events, computed on first use and
/// shared by every spec that sealed the path (survival tier latency).
struct PathShared<'e> {
    events: &'e [PathEvent<'e>],
    /// Each event's sealed version, as line counts.
    counts: std::cell::OnceCell<Vec<LineCounts<'e>>>,
    /// Each event's removed lines per copy ([`informed_removals`] of its
    /// recorded base and version); `None` without a recorded base.
    removals: std::cell::OnceCell<Vec<Option<LineCounts<'e>>>>,
}

impl<'e> PathShared<'e> {
    fn new(events: &'e [PathEvent<'e>]) -> Self {
        Self {
            events,
            counts: std::cell::OnceCell::new(),
            removals: std::cell::OnceCell::new(),
        }
    }

    fn counts(&self) -> &Vec<LineCounts<'e>> {
        self.counts
            .get_or_init(|| self.events.iter().map(|e| counts(e.new.lines())).collect())
    }

    fn removals(&self) -> &Vec<Option<LineCounts<'e>>> {
        self.removals.get_or_init(|| {
            // Finding 214: `informed_removals(old, new)` from the per event
            // counts; a recorded base that is another event's sealed text
            // (the same loaded blob) reuses that event's counts too.
            let counts_new = self.counts();
            let by_text: HashMap<*const u8, usize> = self
                .events
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.deleted)
                .map(|(i, e)| (e.new.as_ptr(), i))
                .collect();
            self.events
                .iter()
                .zip(counts_new)
                .map(|(e, kept)| {
                    let old = e.old.as_deref()?;
                    let own;
                    let before = match by_text.get(&old.as_ptr()) {
                        Some(&j) if *self.events[j].new == *old => &counts_new[j],
                        _ => {
                            own = counts(old.lines());
                            &own
                        }
                    };
                    let r: LineCounts<'e> = before
                        .iter()
                        .filter_map(|(l, n)| {
                            let gone = n.saturating_sub(kept.get(l).copied().unwrap_or(0));
                            (gone > 0).then_some((*l, gone))
                        })
                        .collect();
                    (!r.is_empty()).then_some(r)
                })
                .collect()
        })
    }
}

/// Blob text by hash, loaded once per audit. `None`: binary.
struct Texts<'r> {
    repo: &'r crate::Repository,
    cache: HashMap<String, Option<std::rc::Rc<str>>>,
    /// Finding 214: pre-writ baselines' lookups, once per audit.
    baselines: crate::repo::BaselineCache,
}

impl Texts<'_> {
    fn get(&mut self, hash: &str) -> crate::error::WritResult<Option<std::rc::Rc<str>>> {
        if let Some(t) = self.cache.get(hash) {
            return Ok(t.clone());
        }
        let bytes = self.repo.object_content(hash)?;
        let t = (!crate::diff::is_binary(&bytes))
            .then(|| std::rc::Rc::from(String::from_utf8_lossy(&bytes).as_ref()));
        self.cache.insert(hash.to_string(), t.clone());
        Ok(t)
    }

    /// Like [`Self::get`], with a missing blob read as `None`.
    fn get_lenient(&mut self, hash: &str) -> crate::error::WritResult<Option<std::rc::Rc<str>>> {
        match self.get(hash) {
            Err(crate::error::WritError::ObjectNotFound(_)) => Ok(None),
            r => r,
        }
    }
}

/// Specs to audit since `since` (the last green result): those with a seal
/// after it or committed after it. `None`: every spec.
pub fn specs_since(
    repo: &crate::Repository,
    since: Option<chrono::DateTime<chrono::Utc>>,
) -> crate::error::WritResult<Vec<String>> {
    let mut ids = Vec::new();
    for spec in repo.list_specs()? {
        let Some(since) = since else {
            ids.push(spec.id);
            continue;
        };
        let committed_after = spec.committed_at.is_some_and(|t| t > since);
        let sealed_after = spec.sealed_by.iter().rev().any(|id| {
            repo.load_seal(id)
                .map(|s| s.timestamp > since)
                .unwrap_or(false)
        });
        if committed_after || sealed_after {
            ids.push(spec.id);
        }
    }
    ids.sort();
    Ok(ids)
}

/// Added-line survival of `spec_ids` (finding 77 semantics).
///
/// For each spec and each path its seals recorded, the candidates are the
/// spec's **distinctive** additions (the [`anchor_seal`] rule: not blank,
/// and not text the file had before the spec's first seal of it):
///
/// 1. the lines its last sealed version added relative to that base, and
/// 2. lines one of its seals added and a later seal of its own removed
///    under `--allow-removals` or `--force` (finding 42 variant B: the
///    override is the only record that the removal was unchecked).
///
/// A candidate the target lacks (by content, per copy; a moved block
/// survives, finding 53) is **superseded** when a later seal removed it
/// while its recorded base held it (not counting the spec's own seals that
/// overrode the own-line check for the path, `--allow-removals`/`--force`)
/// ([`informed_removals`]), or when a later seal of
/// a spec since committed to git recorded the file without it. Otherwise
/// it is **lost**, named with the seal that added it. A file the spec's
/// last seal deleted is lost when the target still has it and no later
/// seal wrote it again.
pub fn audit(
    repo: &crate::Repository,
    spec_ids: &[String],
    against: Against,
) -> crate::error::WritResult<AuditReport> {
    if let Some(main) = main_checkout(repo) {
        return audit_with(&main, spec_ids, against, None);
    }
    audit_with(repo, spec_ids, against, None)
}

/// [`audit`] against the tree `writ finish` will commit: `staged` maps each
/// path finish stages to its sealed content (`None`: a staged deletion);
/// every other path is read at HEAD.
pub fn audit_finish(
    repo: &crate::Repository,
    spec_ids: &[String],
    staged: &HashMap<String, Option<Vec<u8>>>,
) -> crate::error::WritResult<AuditReport> {
    audit_with(repo, spec_ids, Against::FinishTree, Some(staged))
}

/// Ruling 177: whether an override seal's removal from one path was a move
/// into another path of the same seal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideMove {
    /// Removed lines that reappeared in `to` (all of them for a move).
    pub reappeared: usize,
    /// Removed lines in all.
    pub of: usize,
    /// The path of the same seal they reappeared in (the best one when
    /// only some did).
    pub to: Option<String>,
    /// Every removed line reappeared whole, byte for byte, in order, among
    /// the lines this seal added to `to`.
    pub full: bool,
}

/// Ruling 177, from the seal's records only. `removed` is in the order the
/// lines stood in `path`. Destinations are the other paths this same seal
/// recorded (a later seal never counts: the loss was real at this seal).
/// A move needs every removed line, blanks included, to appear byte for
/// byte and in order among the lines the seal added to one path; else the
/// path holding most of them (by count) is named with how many.
pub fn move_check(
    seal: &Seal,
    path: &str,
    removed: &[&str],
    mut text: impl FnMut(&Option<String>) -> String,
) -> OverrideMove {
    let mut best = OverrideMove {
        of: removed.len(),
        ..Default::default()
    };
    if removed.is_empty() {
        return best;
    }
    for c in seal
        .changes
        .iter()
        .filter(|c| c.path != path && c.new_hash.is_some())
    {
        let (added, _) = crate::handoff::line_delta(&text(&c.old_hash), &text(&c.new_hash));
        // In order: `removed` is a subsequence of `added`.
        let mut it = added.iter();
        if removed.iter().all(|r| it.any(|a| a == r)) {
            return OverrideMove {
                reappeared: removed.len(),
                of: removed.len(),
                to: Some(c.path.clone()),
                full: true,
            };
        }
        let mut pool: LineCounts<'_> = LineCounts::default();
        for a in &added {
            *pool.entry(a.as_str()).or_insert(0) += 1;
        }
        let n = removed
            .iter()
            .filter(|r| match pool.get_mut(**r) {
                Some(k) if *k > 0 => {
                    *k -= 1;
                    true
                }
                _ => false,
            })
            .count();
        if n > best.reappeared {
            best.reappeared = n;
            best.to = Some(c.path.clone());
        }
    }
    best
}

/// [`move_check`] for an override record, reading blobs from the store.
pub fn override_move(
    repo: &crate::Repository,
    seal: &Seal,
    o: &crate::seal::OverrideContext,
) -> OverrideMove {
    let removed: Vec<&str> = o.lines.iter().map(String::as_str).collect();
    move_check(seal, &o.path, &removed, |h| {
        h.as_deref()
            .and_then(|h| repo.object_content(h).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    })
}

/// The override's resolution and line for finish, handoff and the
/// receipt: ruling 177's "moved N own line(s) from X to Y" for a move,
/// else the record's own wording (finding 122), with "N of M reappeared
/// in Y" when some did.
pub fn describe_override(
    repo: &crate::Repository,
    seal: &Seal,
    o: &crate::seal::OverrideContext,
) -> (String, String) {
    let id12 = &seal.id[..seal.id.len().min(12)];
    let mv = override_move(repo, seal, o);
    let to = mv.to.clone().unwrap_or_default();
    if mv.full {
        return (
            "moved".to_string(),
            format!(
                "{} moved {} own line(s) from {} to {to} (seal {id12})",
                seal.agent.id, mv.of, o.path
            ),
        );
    }
    let base = o.describe(&seal.agent.id, &seal.id);
    if mv.reappeared == 0 {
        return (o.resolution().to_string(), base);
    }
    (
        o.resolution().to_string(),
        format!("{base}; {} of {} reappeared in {to}", mv.reappeared, mv.of),
    )
}

/// Ruling 177: one move a seal made, from its records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealMove {
    pub seal: String,
    /// The agent that made the seal.
    pub by: String,
    pub from: String,
    pub to: String,
    pub lines: usize,
    /// Agents other than `by` whose sealed lines were moved (by the seal
    /// that last added each line); empty when all were `by`'s own.
    pub owners: Vec<String>,
}

impl SealMove {
    /// "moved N own line(s) from X to Y" or "moved N of <agent>'s line(s)
    /// from X to Y".
    pub fn describe(&self) -> String {
        let id12 = &self.seal[..self.seal.len().min(12)];
        match crate::seal::join_names(&self.owners) {
            None => format!(
                "{} moved {} own line(s) from {} to {} (seal {id12})",
                self.by, self.lines, self.from, self.to
            ),
            Some(o) => format!(
                "{} moved {} of {o}'s line(s) from {} to {} (seal {id12})",
                self.by, self.lines, self.from, self.to
            ),
        }
    }
}

/// Ruling 177: the moves `seal` made. A path the seal took non-blank lines
/// out of is a move when every one of them reappears, byte for byte and in
/// order, among the lines the same seal added to one other path. `history`
/// is every seal in the store (any order); it names whose lines they were.
pub fn seal_moves(repo: &crate::Repository, seal: &Seal, history: &[Seal]) -> Vec<SealMove> {
    let text = |h: &Option<String>| -> String {
        h.as_deref()
            .and_then(|h| repo.object_content(h).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for c in &seal.changes {
        if c.old_hash.is_none() {
            continue;
        }
        let old = text(&c.old_hash);
        let new = text(&c.new_hash);
        let now: HashSet<&str> = new.lines().collect();
        let removed: Vec<&str> = old
            .lines()
            .filter(|l| !now.contains(l) && !l.trim().is_empty())
            .collect();
        let mv = move_check(seal, &c.path, &removed, |h| text(h));
        if !mv.full {
            continue;
        }
        // Whose lines: the newest earlier seal of the path that added each.
        let mut earlier: Vec<&Seal> = history
            .iter()
            .filter(|h| h.timestamp < seal.timestamp && h.changes.iter().any(|x| x.path == c.path))
            .collect();
        earlier.sort_by_key(|h| std::cmp::Reverse(h.timestamp));
        let mut owners: std::collections::BTreeSet<String> = Default::default();
        let mut adds: Vec<(&Seal, HashSet<String>)> = Vec::new();
        for l in &removed {
            let adder = earlier.iter().enumerate().find_map(|(i, h)| {
                if adds.len() <= i {
                    let x = h.changes.iter().find(|x| x.path == c.path).unwrap();
                    let (a, _) = crate::handoff::line_delta(&text(&x.old_hash), &text(&x.new_hash));
                    adds.push((h, a.into_iter().collect()));
                }
                adds[i].1.contains(*l).then_some(adds[i].0)
            });
            if let Some(h) = adder {
                if h.spec_id != seal.spec_id && h.agent.id != seal.agent.id {
                    owners.insert(h.agent.id.clone());
                }
            }
        }
        out.push(SealMove {
            seal: seal.id.clone(),
            by: seal.agent.id.clone(),
            from: c.path.clone(),
            to: mv.to.unwrap_or_default(),
            lines: removed.len(),
            owners: owners.into_iter().collect(),
        });
    }
    out
}

/// Ruling 177 (c), for the hook's one-line notice: moves made after
/// `after` by another agent that moved `agent`'s sealed lines, oldest
/// first. Read only; the caller keeps what it already told (and `after`),
/// so each move is told once. Cost: only seals newer than `after` are
/// diffed.
pub fn moves_of_agents_lines(
    repo: &crate::Repository,
    agent: &str,
    after: Option<chrono::DateTime<chrono::Utc>>,
) -> crate::error::WritResult<Vec<SealMove>> {
    let mut history = repo.log_all()?;
    history.sort_by_key(|s| s.timestamp);
    let mut out = Vec::new();
    for s in history
        .iter()
        .filter(|s| after.is_none_or(|a| s.timestamp > a) && s.agent.id != agent)
    {
        out.extend(
            seal_moves(repo, s, &history)
                .into_iter()
                .filter(|m| m.owners.iter().any(|o| o == agent)),
        );
    }
    Ok(out)
}

/// The one line the hook gives the agent whose lines were moved.
pub fn move_notice(m: &SealMove) -> String {
    format!(
        "writ: {} moved {} of your sealed line(s) from {} to {} (seal {}); nothing was lost",
        m.by,
        m.lines,
        m.from,
        m.to,
        &m.seal[..m.seal.len().min(12)]
    )
}

/// [`audit_finish`] against the tree a finish of `spec_ids` stages: each
/// path of [`crate::Repository::finish_plan`] with its sealed content.
/// The one input `writ finish`'s survival gate and the receipt for a
/// pending finish both use.
pub fn audit_finish_plan(
    repo: &crate::Repository,
    spec_ids: &[String],
) -> crate::error::WritResult<AuditReport> {
    let plan = repo.finish_plan(spec_ids)?;
    let mut staged = HashMap::new();
    for (path, hash) in &plan.stage {
        let content = match hash {
            Some(h) => Some(repo.object_content(h)?),
            None => None,
        };
        staged.insert(path.clone(), content);
    }
    audit_finish(repo, spec_ids, &staged)
}

/// Sprint 12 item 2 (design section 3 rule 6): survival always judges from
/// the main checkout, so committed specs are audited against main's HEAD
/// (not a worktree branch that forked before them) and one cache and one
/// anchor, keyed on main's HEAD, serve every checkout. `Some` when `repo`
/// is open in a linked worktree and main opens.
fn main_checkout(repo: &crate::Repository) -> Option<crate::Repository> {
    let wt = repo.worktree()?;
    crate::Repository::open(&wt.main_root).ok()
}

/// Sprint 12 item 2 (design section 3 rule 4): the checkout a spec's
/// uncommitted work lives in: the workspace of its newest seal when that is
/// a git worktree, else this checkout. `None` when that worktree's path is
/// gone: its open work cannot be read anywhere (the sealed lines stay in
/// the store, and finish folds them once the spec is done).
fn checkout_of(repo: &crate::Repository, seals: &[Seal]) -> Option<std::path::PathBuf> {
    let ws = seals
        .iter()
        .max_by_key(|s| s.timestamp)
        .map(|s| s.workspace.as_str());
    match ws
        .filter(|w| *w != repo.active_workspace())
        .and_then(|w| crate::workspace::WorkspaceConfig::load(repo.writ_dir(), w))
        .filter(|c| c.is_git_worktree())
    {
        None => Some(repo.root().to_path_buf()),
        Some(c) => Some(std::path::PathBuf::from(c.path)).filter(|p| p.is_dir()),
    }
}

fn audit_with(
    repo: &crate::Repository,
    spec_ids: &[String],
    against: Against,
    staged: Option<&HashMap<String, Option<Vec<u8>>>>,
) -> crate::error::WritResult<AuditReport> {
    use std::time::Instant;
    let started = Instant::now();

    // Every seal in the store (global chain and every spec chain), oldest
    // first: under seal isolation most seals are only on spec chains.
    let (mut all_seals, _) = store_seals(repo)?;
    all_seals.sort_by_key(|s| s.timestamp);
    // Finding 136: store order (each seal's parent), for "was this content
    // sealed before that seal" independent of wall clocks.
    let parents: HashMap<&str, Option<&str>> = all_seals
        .iter()
        .map(|s| (s.id.as_str(), s.parent.as_deref()))
        .collect();
    let mut by_path: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
    for (si, seal) in all_seals.iter().enumerate() {
        for (ci, change) in seal.changes.iter().enumerate() {
            by_path
                .entry(change.path.as_str())
                .or_default()
                .push((si, ci));
        }
    }
    let committed: HashSet<String> = repo
        .list_specs()?
        .into_iter()
        .filter(|s| s.commit_state != crate::spec::CommitState::Uncommitted)
        .map(|s| s.id)
        .collect();
    let mut not_committed = Vec::new();
    let writ_ignore = crate::ignore::IgnoreRules::load(repo.root());
    let mut texts = Texts {
        repo,
        cache: HashMap::new(),
        baselines: Default::default(),
    };

    // Phase 1, per spec: its seals, own versions, paths and targets.
    struct Prep {
        spec_rec: crate::spec::Spec,
        spec_id: String,
        seals: Vec<Seal>,
        own: HashMap<String, OwnVersion>,
        paths: Vec<String>,
        targets: HashMap<String, Vec<u8>>,
        git_ignored: HashSet<String>,
        at_head: bool,
    }
    let mut preps: Vec<Prep> = Vec::with_capacity(spec_ids.len());
    for spec_id in spec_ids {
        let spec_rec = repo.resolve_spec(spec_id)?;
        let resolved = spec_rec.id.clone();
        if against == Against::Head && !committed.contains(&resolved) {
            not_committed.push(spec_id.clone());
            continue;
        }
        let mut seals = repo.spec_seals(spec_id)?;
        seals.reverse();
        let own = own_versions(&seals);
        let mut paths: Vec<String> = own.keys().cloned().collect();
        paths.sort();

        let mut git_ignored = HashSet::new();
        let at_head = match against {
            Against::Head | Against::FinishTree => true,
            Against::Auto => committed.contains(&resolved),
            Against::WorkingTree => false,
        };
        let targets: HashMap<String, Vec<u8>> = match at_head {
            false => {
                // Finding 123: an open spec's sealed path that git and writ
                // both ignore (and HEAD does not hold) is named now, while
                // its holder can still fix it, whether or not it is on disk.
                let both: Vec<String> = paths
                    .iter()
                    .filter(|p| writ_ignore.is_path_ignored(p))
                    .cloned()
                    .collect();
                if !both.is_empty() {
                    if let Ok(at) = repo.git_head_blobs(&both) {
                        git_ignored = repo
                            .git_ignored(&both)
                            .into_iter()
                            .filter(|p| !at.contains_key(p))
                            .collect();
                    }
                }
                // Sprint 12 item 2, design section 3 rule 4: a spec whose
                // seals were made in a git worktree is read from that
                // worktree's files.
                let Some(root) = checkout_of(repo, &seals) else {
                    continue;
                };
                paths
                    .iter()
                    .filter_map(|p| {
                        std::fs::read(root.join(p.as_str()))
                            .ok()
                            .map(|c| (p.clone(), c))
                    })
                    .collect()
            }
            true => {
                let owned: Vec<String> = paths
                    .iter()
                    .filter(|p| !staged.is_some_and(|m| m.contains_key(*p)))
                    .cloned()
                    .collect();
                let mut blobs = repo.git_head_blobs(&owned)?;
                let absent: Vec<String> = owned
                    .into_iter()
                    .filter(|p| !blobs.contains_key(p))
                    .collect();
                git_ignored = repo.git_ignored(&absent);
                for (p, content) in staged.into_iter().flatten() {
                    if let Some(c) = content {
                        if own.contains_key(p) {
                            blobs.insert(p.clone(), c.clone());
                        }
                    }
                }
                blobs
            }
        };
        preps.push(Prep {
            spec_rec,
            spec_id: spec_id.clone(),
            seals,
            own,
            paths,
            targets,
            git_ignored,
            at_head,
        });
    }

    // Phase 2, per path (shared by every spec that sealed it): its events
    // in store order. Built once per path, not once per spec and path.
    let mut path_events: HashMap<&str, Vec<PathEvent<'_>>> = HashMap::new();
    for prep in &preps {
        for path in &prep.paths {
            if path_events.contains_key(path.as_str()) {
                continue;
            }
            let mut events = Vec::new();
            for &(si, ci) in by_path.get(path.as_str()).map(Vec::as_slice).unwrap_or(&[]) {
                let seal = &all_seals[si];
                let change = &seal.changes[ci];
                let deleted =
                    change.change_type == ChangeType::Deleted || change.new_hash.is_none();
                let new = match change.new_hash.as_deref() {
                    Some(h) if !deleted => match texts.get_lenient(h)? {
                        Some(t) => t,
                        None => continue,
                    },
                    _ => std::rc::Rc::from(""),
                };
                let old = match change.old_hash.as_deref() {
                    Some(h) => texts.get_lenient(h)?,
                    None => None,
                };
                events.push(PathEvent {
                    seal,
                    old,
                    new,
                    deleted,
                });
            }
            path_events.insert(path.as_str(), events);
        }
    }
    // Per path, derived from its events on first use and shared by every
    // spec: each event's line counts and the lines it removed.
    let shared: HashMap<&str, PathShared<'_>> = path_events
        .iter()
        .map(|(p, ev)| (*p, PathShared::new(ev)))
        .collect();

    // Phase 3, per spec and path: the audit.
    let mut histories: HashMap<&str, LineHistory> = HashMap::new();
    let mut specs = Vec::with_capacity(preps.len());
    for prep in &preps {
        let Prep {
            spec_rec,
            spec_id,
            seals,
            own,
            paths,
            targets,
            git_ignored,
            at_head,
        } = prep;
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let events = &path_events[path.as_str()];
            let target = targets
                .get(path)
                .map(|b| String::from_utf8_lossy(b).into_owned());
            let own_last = own[path].times.last().copied().unwrap_or_default();
            let deleted_later = target.is_none()
                && events
                    .last()
                    .is_some_and(|e| e.deleted && e.seal.timestamp > own_last);
            // Finding 116: when the spec's own last seal of an ignored path
            // recorded its deletion, that seal retired it: the path is
            // checked as a sealed deletion, never noted as sealed-but-ignored.
            let retired = own[path].last_new.is_none();
            if deleted_later
                || ((target.is_none() || !*at_head)
                    && !retired
                    && git_ignored.contains(path.as_str()))
            {
                let status = if deleted_later {
                    FileAuditStatus::DeletedLater
                } else if writ_ignore.is_path_ignored(path) {
                    FileAuditStatus::IgnoredByGitAndWrit
                } else {
                    FileAuditStatus::IgnoredByGit
                };
                files.push(FileSurvival {
                    path: path.clone(),
                    seal_id: seals
                        .iter()
                        .rev()
                        .find(|s| s.changes.iter().any(|c| &c.path == path))
                        .map(|s| s.id.clone())
                        .unwrap_or_default(),
                    status,
                    checked: 0,
                    skipped: 0,
                    earlier: Default::default(),
                    lost: Vec::new(),
                    superseded: Vec::new(),
                    captured: Vec::new(),
                    relied: Vec::new(),
                });
                continue;
            }
            let history = histories
                .entry(path.as_str())
                .or_insert_with(|| line_history(events));
            files.push(audit_file(
                spec_rec,
                spec_id,
                path,
                seals,
                &own[path],
                events,
                &shared[path.as_str()],
                history,
                target.as_deref(),
                &committed,
                &parents,
                &mut texts,
            )?);
        }

        let (checked, lost, superseded) = files.iter().fold((0, 0, 0), |(c, l, s), f| {
            (c + f.checked, l + f.lost.len(), s + f.superseded.len())
        });
        specs.push(SpecSurvival {
            spec_id: spec_id.clone(),
            files,
            checked,
            lost,
            superseded,
        });
    }

    let (checked, lost, superseded, skipped) =
        specs.iter().fold((0, 0, 0, 0), |(c, l, s, k), sp| {
            let sk: usize = sp.files.iter().map(|f| f.skipped).sum();
            (c + sp.checked, l + sp.lost, s + sp.superseded, k + sk)
        });
    Ok(AuditReport {
        against,
        specs,
        checked,
        lost,
        superseded,
        skipped,
        not_committed,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// When each line first appeared in any sealed version of a path (in a
/// seal's recorded base or its result), from all its events. Built once
/// per path per audit.
/// Each line text's first appearance on the path: when, and (finding 221)
/// the spec whose seal first held it in its sealed version (None when it
/// first appears as a seal's recorded base, i.e. before writ sealed it).
type LineHistory = HashMap<String, (chrono::DateTime<chrono::Utc>, Option<std::rc::Rc<str>>)>;

fn line_history(events: &[PathEvent<'_>]) -> LineHistory {
    let mut out: LineHistory = HashMap::new();
    let mut seen_texts: HashSet<*const u8> = HashSet::new();
    for e in events {
        let t = e.seal.timestamp;
        let spec: Option<std::rc::Rc<str>> = e.seal.spec_id.as_deref().map(std::rc::Rc::from);
        let texts = [(e.old.as_deref(), None), (Some(&*e.new), spec)];
        for (text, by) in texts {
            let Some(text) = text else { continue };
            // Consecutive events share blobs; read each text once.
            if !seen_texts.insert(text.as_ptr()) {
                continue;
            }
            for l in text.lines() {
                match out.get_mut(l) {
                    Some((first, _)) if *first <= t => {}
                    Some(slot) => *slot = (t, by.clone()),
                    None => {
                        out.insert(l.to_string(), (t, by.clone()));
                    }
                }
            }
        }
    }
    out
}

/// A candidate addition: where it was, what it says, who added it, and
/// after when a removal of it counts.
struct Candidate {
    line: usize,
    text: String,
    added_by: String,
    removed_by: Option<String>,
    after: chrono::DateTime<chrono::Utc>,
}

/// Is `seal` an override of the own-line check for `path`?
fn overridden(seal: &Seal, path: &str) -> bool {
    seal.forced || seal.allow_removals.iter().any(|p| p == path)
}

#[allow(clippy::too_many_arguments)]
/// Finding 136: whether seal `o` precedes seal `e` in store order, on
/// `events` (one path's events). The store's own order is the parent
/// links (each spec chain, and a chain's first seal hangs off the head it
/// forked from) plus content: a seal whose recorded old version of the path
/// is exactly another seal's sealed version came after that seal (the
/// object existed when it sealed). `o` precedes `e` when `o` is reachable
/// backwards from `e` and not the reverse. When neither is reachable from
/// the other, or both are (the same text sealed twice), the store records
/// no order between them and the seal timestamps decide: the only place
/// this rule falls back to the clock.
fn store_before(
    events: &[PathEvent<'_>],
    parents: &HashMap<&str, Option<&str>>,
    o: &Seal,
    e: &Seal,
) -> bool {
    let reaches = |from: &Seal, target: &str| -> bool {
        let mut stack: Vec<&str> = vec![from.id.as_str()];
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if x == target && x != from.id {
                return true;
            }
            if let Some(Some(p)) = parents.get(x) {
                stack.push(p);
            }
            for ev in events.iter().filter(|ev| ev.seal.id == x) {
                if let Some(old) = ev.old.as_deref() {
                    stack.extend(
                        events
                            .iter()
                            .filter(|y| y.seal.id != x && !y.deleted && *y.new == *old)
                            .map(|y| y.seal.id.as_str()),
                    );
                }
            }
        }
        false
    };
    match (reaches(e, &o.id), reaches(o, &e.id)) {
        (true, false) => true,
        (false, true) => false,
        _ => o.timestamp < e.timestamp,
    }
}

/// Finding 272: the newest commit on HEAD's first-parent line at or before
/// `at` whose blob of `path` is not one of `own` (the spec's own sealed
/// versions), as text. None without git, when no such commit has the path,
/// or for binary content.
#[cfg(feature = "bridge")]
fn git_text_before_own(
    repo: &crate::Repository,
    path: &str,
    at: Option<chrono::DateTime<chrono::Utc>>,
    own: &[&str],
) -> Option<String> {
    let g = git2::Repository::discover(repo.root()).ok()?;
    let workdir = g.workdir()?.canonicalize().ok()?;
    let prefix = repo
        .root()
        .canonicalize()
        .ok()?
        .strip_prefix(&workdir)
        .ok()?
        .join(path);
    let mut commit = g.head().ok()?.peel_to_commit().ok()?;
    if let Some(at) = at {
        while commit.time().seconds() > at.timestamp() {
            commit = commit.parent(0).ok()?;
        }
    }
    loop {
        let entry = commit.tree().ok()?.get_path(&prefix).ok()?;
        let blob = g.find_blob(entry.id()).ok()?;
        if crate::diff::is_binary(blob.content()) {
            return None;
        }
        let text = String::from_utf8_lossy(blob.content()).into_owned();
        if !own.contains(&text.as_str()) {
            return Some(text);
        }
        commit = commit.parent(0).ok()?;
    }
}
#[cfg(not(feature = "bridge"))]
fn git_text_before_own(
    _repo: &crate::Repository,
    _path: &str,
    _at: Option<chrono::DateTime<chrono::Utc>>,
    _own: &[&str],
) -> Option<String> {
    None
}

fn audit_file(
    spec_rec: &crate::spec::Spec,
    spec_id: &str,
    path: &str,
    own_seals: &[Seal],
    v: &OwnVersion,
    events: &[PathEvent<'_>],
    shared: &PathShared<'_>,
    history: &LineHistory,
    target: Option<&str>,
    committed: &HashSet<String>,
    parents: &HashMap<&str, Option<&str>>,
    texts: &mut Texts<'_>,
) -> crate::error::WritResult<FileSurvival> {
    let own_events: Vec<&PathEvent<'_>> = events
        .iter()
        .filter(|e| e.seal.spec_id.as_deref() == Some(spec_id))
        .collect();
    let last_seal = own_seals
        .iter()
        .rev()
        .find(|s| s.changes.iter().any(|c| c.path == path));
    let last_time = v.times.last().copied().unwrap_or_default();
    let mut file = FileSurvival {
        path: path.to_string(),
        seal_id: last_seal.map(|s| s.id.clone()).unwrap_or_default(),
        status: FileAuditStatus::Checked,
        checked: 0,
        skipped: 0,
        earlier: Default::default(),
        lost: Vec::new(),
        superseded: Vec::new(),
        captured: Vec::new(),
        relied: Vec::new(),
    };

    let Some(last_hash) = v.last_new.as_deref() else {
        let recreated = events
            .iter()
            .any(|e| e.seal.timestamp > last_time && !e.deleted);
        file.status = match (target.is_some(), recreated) {
            (false, _) => FileAuditStatus::DeletedAsSealed,
            (true, true) => FileAuditStatus::RecreatedLater,
            (true, false) => FileAuditStatus::DeletedButPresent,
        };
        return Ok(file);
    };
    let version = match texts.get(last_hash) {
        Ok(Some(t)) => t,
        Ok(None) => {
            file.status = FileAuditStatus::Binary;
            return Ok(file);
        }
        Err(crate::error::WritError::ObjectNotFound(_)) => {
            file.status = FileAuditStatus::Unreadable;
            return Ok(file);
        }
        Err(e) => return Err(e),
    };
    // Finding 106: a path whose history starts in git (no writ version
    // before the spec's first seal) takes its base from the spec's genesis
    // snapshot or git, not the empty file.
    let git_base = match v.first_old {
        Some(_) => None,
        None => {
            let first = v.times.first().copied();
            let found =
                texts
                    .repo
                    .baseline_text_cached(spec_rec, path, first, &mut texts.baselines)?;
            // Finding 272: a base equal to one of the spec's own sealed
            // versions was made from the spec's work (git commit times are
            // whole seconds, so the finish commit of a seal made in the same
            // second reads as "at or before" it). The base is the newest
            // commit before that whose blob is not one of them.
            let own: Vec<&str> = own_events.iter().map(|e| &*e.new).collect();
            match found {
                Some(t) if own.contains(&t.as_str()) => {
                    git_text_before_own(texts.repo, path, first, &own)
                }
                other => other,
            }
            .map(|t| std::rc::Rc::<str>::from(t.as_str()))
        }
    };
    let base = match v.first_old.as_deref() {
        Some(h) => texts
            .get_lenient(h)?
            .unwrap_or_else(|| std::rc::Rc::from("")),
        None => git_base.clone().unwrap_or_else(|| std::rc::Rc::from("")),
    };
    // Non-distinctive: blank, or text the file held before the spec first
    // sealed it, in its base or in any earlier sealed version (the anchor
    // rule: a stale rewrite that restores old text says nothing).
    // Only the spec's own lines are ever asked about, so only those are
    // looked up in the path's history (first time each line appeared).
    let first_own = own_events.first().map(|e| e.seal.timestamp);
    let mut in_base: HashSet<&str> = base.lines().collect();
    if let Some(t) = first_own {
        for e in &own_events {
            in_base.extend(
                e.new
                    .lines()
                    .filter(|l| history.get(*l).is_some_and(|(first, _)| *first < t)),
            );
        }
    }
    let distinctive = |l: &str| !l.trim().is_empty() && !in_base.contains(l);

    // The spec's own seals of the file as (previous own version, sealed).
    let steps: Vec<(&str, &str)> = own_events
        .iter()
        .enumerate()
        .map(|(k, e)| {
            let prev: &str = if k == 0 {
                &base
            } else {
                &own_events[k - 1].new
            };
            (prev, &*e.new)
        })
        .collect();
    // Finding 105: a foreign seal that recorded removing `l` but never saw
    // the own seal that added it (its version is a stale copy).
    // The path's earliest known version: the first event's recorded base,
    // or what it sealed when the file was new to writ.
    let genesis: HashSet<&str> = match events.first() {
        Some(e) => match (e.old.as_deref(), git_base.as_deref()) {
            (Some(old), _) => old.lines().collect(),
            (None, Some(g)) if own_events.first().is_some_and(|o| std::ptr::eq(*o, e)) => {
                g.lines().collect()
            }
            (None, _) => e.new.lines().collect(),
        },
        None => HashSet::new(),
    };
    // Finding 214: each step's line counts are the path's per event counts
    // (the previous own event's for its old side, the base's for the first).
    let event_counts_all = shared.counts();
    let own_idx: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, e)| e.seal.spec_id.as_deref() == Some(spec_id))
        .map(|(i, _)| i)
        .collect();
    let base_counts = counts(base.lines());
    let before: Vec<&LineCounts<'_>> = (0..own_idx.len())
        .map(|k| match k {
            0 => &base_counts,
            _ => &event_counts_all[own_idx[k - 1]],
        })
        .collect();
    let kept: Vec<&LineCounts<'_>> = own_idx.iter().map(|&i| &event_counts_all[i]).collect();
    let steps = SealStep::all_with_counts(&steps, &before, &kept, &in_base, Some(&genesis));
    // Which own seal added each distinctive text (the latest that did).
    let mut adder: HashMap<&str, &str> = HashMap::new();
    for (step, e) in steps.iter().zip(&own_events) {
        for l in &step.adds {
            adder.insert(l, e.seal.id.as_str());
        }
    }
    let last_id = file.seal_id.clone();

    let target_text = target.unwrap_or("");
    let have = counts(target_text.lines());
    let version_lines = split_lines(&version);
    let mut candidates: Vec<Candidate> = Vec::new();

    // 1. Additions in the last sealed version.
    let added: Vec<usize> = additions(&base, &version)
        .into_iter()
        .map(|(i, _)| i)
        .collect();
    let (kept, skipped): (Vec<usize>, Vec<usize>) = added
        .into_iter()
        .partition(|&i| distinctive(version_lines[i]));
    file.skipped += skipped.len();
    // Finding 221: where each skipped line that is not blank was first
    // sealed (a spec id; "" for text the file held before writ sealed it).
    for &i in &skipped {
        let l = version_lines[i];
        if l.trim().is_empty() {
            continue;
        }
        let by = history
            .get(l)
            .filter(|(first, _)| first_own.is_some_and(|t| *first < t))
            .and_then(|(_, by)| by.as_deref())
            .unwrap_or("");
        *file.earlier.entry(by.to_string()).or_default() += 1;
    }
    file.checked += kept.len();
    let mut relied: LineCounts<'_> = LineCounts::default();
    {
        let mut kc: LineCounts<'_> = LineCounts::default();
        for &i in &kept {
            *kc.entry(version_lines[i]).or_default() += 1;
        }
        let vc = counts(version_lines.iter().copied());
        for (l, _) in kc {
            let need = have.get(l).copied().unwrap_or(0).min(vc[l]);
            if need > 0 {
                relied.insert(l, need);
            }
        }
    }
    for i in content_gone(kept, &version_lines, &have) {
        let text = version_lines[i];
        candidates.push(Candidate {
            line: i + 1,
            text: text.to_string(),
            added_by: adder.get(text).map_or(last_id.clone(), |s| s.to_string()),
            removed_by: None,
            after: last_time,
        });
    }

    // 2. Own additions that an own overridden seal removed (CC decision
    // C): intentional, the agent was refused and overrode on the record,
    // unless the override recorded another spec's sealed content in their
    // place (captured: yellow).
    // Line counts of each event's sealed version, computed once, on use.
    let event_counts = || shared.counts();
    // Per event, the lines it replaced in place with text new to the file
    // (finding 105), computed on first use.
    let in_place: Vec<std::cell::OnceCell<HashSet<&str>>> =
        events.iter().map(|_| std::cell::OnceCell::new()).collect();
    let rewrote = |i: usize, l: &str| -> bool {
        let e = &events[i];
        let Some(old) = e.old.as_deref() else {
            return false;
        };
        in_place[i]
            .get_or_init(|| {
                let old_lines: HashSet<&str> = old.lines().collect();
                replaced_in_place(old, &e.new, |x| {
                    !x.trim().is_empty()
                        && !old_lines.contains(x)
                        && !in_base.contains(x)
                        && !genesis.contains(x)
                        && history
                            .get(x)
                            .is_none_or(|(first, _)| *first >= e.seal.timestamp)
                })
            })
            .contains(l)
    };
    let unseen_removal =
        |l: &str, after: chrono::DateTime<chrono::Utc>, until: chrono::DateTime<chrono::Utc>| {
            events
                .iter()
                .zip(event_counts())
                .enumerate()
                .filter(|(_, (o, _))| o.seal.spec_id.as_deref() != Some(spec_id))
                .filter(|(_, (o, _))| o.seal.timestamp > after && o.seal.timestamp <= until)
                .find(|(i, (o, have))| {
                    !have.contains_key(l)
                        && o.old
                            .as_deref()
                            .is_some_and(|old| old.lines().any(|x| x == l))
                        && !saw_addition_in(have, l, &steps)
                        && !rewrote(*i, l)
                })
                .map(|(_, (o, _))| o.seal)
        };
    // Another spec's sealed additions to the file, built on first use.
    let mut foreign: Option<HashMap<&str, Vec<&Seal>>> = None;
    let mut earlier: HashSet<&str> = HashSet::new();
    for (k, e) in own_events.iter().enumerate() {
        let is_override = overridden(e.seal, path);
        // Against the spec's own previous version of the file (the recorded
        // base is the shared index, which may be another spec's version).
        let old: &str = match k {
            0 => &base,
            _ => &own_events[k - 1].new,
        };
        // Own lines added by an earlier own seal that this seal removed.
        let mut gone: Vec<&str> = steps[k]
            .removed
            .iter()
            .copied()
            .filter(|l| earlier.contains(l))
            .collect();
        earlier.extend(steps[k].adds.iter().copied());
        if gone.is_empty() {
            continue;
        }
        gone.sort_unstable();
        // The capture signature (overrides only): the file this seal
        // recorded is another spec's sealed version, or its new lines are
        // another spec's sealed additions.
        let captured_from = if !is_override {
            None
        } else {
            // Finding 136: a seal can only capture content sealed before
            // it, in store order (`store_before`), never a later seal that
            // happened to record the same text.
            let foreign = foreign.get_or_insert_with(|| {
                let mut m: HashMap<&str, Vec<&Seal>> = HashMap::new();
                for o in events
                    .iter()
                    .filter(|o| o.seal.spec_id.as_deref().is_some_and(|s| s != spec_id))
                {
                    for (_, l) in additions(o.old.as_deref().unwrap_or(""), &o.new) {
                        if distinctive(l) {
                            m.entry(l).or_default().push(o.seal);
                        }
                    }
                }
                m
            });
            events
                .iter()
                .find(|o| {
                    o.seal.spec_id.as_deref().is_some_and(|s| s != spec_id)
                        && !o.deleted
                        && *o.new == *e.new
                        && store_before(events, parents, o.seal, e.seal)
                })
                .map(|o| o.seal)
                .or_else(|| {
                    steps[k].adds.iter().find_map(|l| {
                        foreign.get(l).and_then(|v| {
                            v.iter()
                                .copied()
                                .find(|o| store_before(events, parents, o, e.seal))
                        })
                    })
                })
        };
        let old_lines: Vec<&str> = old.lines().collect();
        // Ruling 177: the own lines this override removed, in file order,
        // checked against the other paths of the same seal.
        let mv = if is_override {
            let gone_set: HashSet<&str> = gone.iter().copied().collect();
            let removed: Vec<&str> = old_lines
                .iter()
                .copied()
                .filter(|l| gone_set.contains(l))
                .collect();
            move_check(e.seal, path, &removed, |h| {
                h.as_deref()
                    .and_then(|h| texts.get_lenient(h).ok().flatten())
                    .map(|t| t.to_string())
                    .unwrap_or_default()
            })
        } else {
            OverrideMove::default()
        };
        for l in gone {
            if have.contains_key(l) || version_lines.contains(&l) {
                if !version_lines.contains(&l) {
                    let e = relied.entry(l).or_default();
                    *e = (*e).max(1);
                }
                if is_override {
                    file.checked += 1;
                }
                continue;
            }
            let line = old_lines.iter().position(|x| *x == l).map_or(0, |i| i + 1);
            if !is_override {
                // Own iteration, unless the removal carried over a foreign
                // seal's stale copy (finding 105: the backstop, whatever
                // the seal-time check did).
                let added_at = own_events[..k]
                    .iter()
                    .rev()
                    .find(|p| p.new.lines().any(|x| x == l))
                    .map(|p| p.seal.timestamp)
                    .unwrap_or_default();
                if unseen_removal(l, added_at, e.seal.timestamp).is_some() {
                    file.checked += 1;
                    file.lost.push(LostLine {
                        line,
                        text: l.to_string(),
                        added_by: adder.get(l).map_or(String::new(), |s| s.to_string()),
                        removed_by: None,
                        gc_more: None,
                    });
                }
                continue;
            }
            file.checked += 1;
            if mv.full {
                file.superseded.push(SupersededLine {
                    line,
                    text: l.to_string(),
                    by_seal: e.seal.id.clone(),
                    by_spec: e.seal.spec_id.clone(),
                    reason: SupersededBy::MovedInSeal,
                });
                continue;
            }
            match captured_from {
                Some(other) => file.captured.push(CapturedLine {
                    line,
                    text: l.to_string(),
                    added_by: adder.get(l).map_or(String::new(), |s| s.to_string()),
                    removed_by: e.seal.id.clone(),
                    other_spec: other.spec_id.clone().unwrap_or_default(),
                    other_seal: other.id.clone(),
                    moved: (mv.reappeared > 0).then(|| mv.clone()),
                }),
                None => file.superseded.push(SupersededLine {
                    line,
                    text: l.to_string(),
                    by_seal: e.seal.id.clone(),
                    by_spec: e.seal.spec_id.clone(),
                    reason: SupersededBy::OwnOverride,
                }),
            }
        }
    }
    file.relied = relied.iter().map(|(l, n)| (line_key(l), *n)).collect();
    file.relied.sort_unstable();
    if candidates.is_empty() {
        return Ok(file);
    }

    // Later removals by any seal: informed (base held the line), per copy.
    // (event index, seal, its line counts, lines it removed per copy)
    type Remover<'s, 'l> = (usize, &'s Seal, &'l LineCounts<'l>, LineCounts<'l>);
    let mut removers: Vec<Remover> = events
        .iter()
        .zip(event_counts())
        .enumerate()
        .zip(shared.removals())
        // Sprint 12 item 2, design section 3 rule 2: a converge seal is
        // never evidence that a line was meant to go; a line a fold dropped
        // stays lost.
        .filter(|((_, (e, _)), _)| e.seal.converged_from.is_none())
        .filter_map(|((i, (e, have)), r)| Some((i, e.seal, have, r.clone()?)))
        .collect();
    for c in candidates {
        let informed = removers.iter_mut().find_map(|(i, seal, new, removed)| {
            if seal.timestamp <= c.after {
                return None;
            }
            // Finding 105: another spec's removal is informed only if its
            // version saw the seal that added the line, or it rewrote the
            // line in place.
            if seal.spec_id.as_deref() != Some(spec_id)
                && !saw_addition_in(new, &c.text, &steps)
                && !rewrote(*i, &c.text)
            {
                return None;
            }
            match removed.get_mut(c.text.as_str()) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    Some(*seal)
                }
                _ => None,
            }
        });
        let by = informed
            .map(|s| (s, SupersededBy::InformedRemoval))
            .or_else(|| {
                events
                    .iter()
                    .filter(|e| e.seal.timestamp > c.after)
                    .filter(|e| {
                        e.seal
                            .spec_id
                            .as_deref()
                            .is_some_and(|s| s != spec_id && committed.contains(s))
                    })
                    .find(|e| !e.new.lines().any(|x| x == c.text))
                    .map(|e| (e.seal, SupersededBy::CommittedSpec))
            })
            .or_else(|| {
                // Ruling 177: a later seal that removed the line from this
                // path and, in the same seal, added every line it removed
                // here, byte for byte and in order, to another path.
                events
                    .iter()
                    .filter(|e| e.seal.timestamp > c.after && !e.deleted)
                    .filter(|e| !e.new.lines().any(|x| x == c.text))
                    .filter(|e| {
                        e.old
                            .as_deref()
                            .is_some_and(|o| o.lines().any(|x| x == c.text))
                    })
                    .find(|e| {
                        let old = e.old.as_deref().unwrap_or("");
                        let now: HashSet<&str> = e.new.lines().collect();
                        let removed: Vec<&str> = old
                            .lines()
                            .filter(|l| !now.contains(l) && !l.trim().is_empty())
                            .collect();
                        move_check(e.seal, path, &removed, |h| {
                            h.as_deref()
                                .and_then(|h| texts.get_lenient(h).ok().flatten())
                                .map(|t| t.to_string())
                                .unwrap_or_default()
                        })
                        .full
                    })
                    .map(|e| (e.seal, SupersededBy::MovedInSeal))
            });
        match by {
            Some((seal, reason)) => file.superseded.push(SupersededLine {
                line: c.line,
                text: c.text,
                by_seal: seal.id.clone(),
                by_spec: seal.spec_id.clone(),
                reason,
            }),
            None => file.lost.push(LostLine {
                line: c.line,
                text: c.text,
                added_by: c.added_by,
                removed_by: c.removed_by,
                gc_more: None,
            }),
        }
    }
    Ok(file)
}

// ── The survival anchor (finding 260) ──

/// `.writ/survival_anchor.json` (finding 260): what the last green, note
/// free run relied on. Read only by the survival tier, never the fast tier.
pub const SURVIVAL_ANCHOR_FILE: &str = "survival_anchor.json";

/// Finding 260: what the last green, note free run relied on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurvivalAnchor {
    pub version: String,
    pub ignore_key: String,
    pub accepted: Vec<String>,
    /// Seal ids in the store at the anchor, sorted.
    pub seals: Vec<String>,
    /// Committed spec ids at the anchor, sorted.
    pub committed: Vec<String>,
    /// Path -> git HEAD blob id at the anchor ("" when HEAD lacks it).
    pub oids: std::collections::BTreeMap<String, String>,
    /// Committed spec -> path -> lines its verdict relied on.
    pub relied:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<(u64, usize)>>>,
    /// Finding 271: committed specs whose seals gc archived before any
    /// anchor saw their lines: never judged, named in a note on every run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unjudged: Vec<String>,
}

impl SurvivalAnchor {
    fn path(repo: &crate::Repository) -> std::path::PathBuf {
        repo.writ_dir().join(SURVIVAL_ANCHOR_FILE)
    }
    /// The anchor file, if its hash is the one the cache recorded.
    fn load(repo: &crate::Repository, key: &str) -> Option<Self> {
        if key.is_empty() {
            return None;
        }
        let b = std::fs::read(Self::path(repo)).ok()?;
        if blake3::hash(&b).to_hex().as_str() != key {
            return None;
        }
        serde_json::from_slice(&b).ok()
    }
    /// Write it; the key for the cache ("" when the write failed).
    fn save(&self, repo: &crate::Repository) -> String {
        let Ok(b) = serde_json::to_vec(self) else {
            return String::new();
        };
        match crate::fsutil::write_advisory(&Self::path(repo), &b) {
            Ok(_) => blake3::hash(&b).to_hex().to_string(),
            Err(_) => String::new(),
        }
    }
}

fn seal_ids_on_disk(repo: &crate::Repository) -> Option<Vec<String>> {
    let mut v: Vec<String> = std::fs::read_dir(repo.writ_dir().join("seals"))
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| {
            e.file_name()
                .to_string_lossy()
                .trim_end_matches(".json")
                .to_string()
        })
        .collect();
    v.sort();
    Some(v)
}

/// HEAD blob id per path ("" when HEAD lacks it); None without git.
#[cfg(feature = "bridge")]
fn head_oids(repo: &crate::Repository, paths: &[&str]) -> Option<HashMap<String, String>> {
    let g = git2::Repository::discover(repo.root()).ok()?;
    let tree = g.head().ok()?.peel_to_tree().ok()?;
    Some(
        paths
            .iter()
            .map(|p| {
                let oid = tree
                    .get_path(std::path::Path::new(p))
                    .ok()
                    .filter(|e| e.kind() == Some(git2::ObjectType::Blob))
                    .map(|e| e.id().to_string())
                    .unwrap_or_default();
                (p.to_string(), oid)
            })
            .collect(),
    )
}
#[cfg(not(feature = "bridge"))]
fn head_oids(_repo: &crate::Repository, _paths: &[&str]) -> Option<HashMap<String, String>> {
    None
}

/// Which committed, unchanged specs the anchor still vouches for, and which
/// must be audited again because a path they relied on changed at HEAD.
fn anchor_carry(
    repo: &crate::Repository,
    a: &SurvivalAnchor,
    candidates: &[String],
) -> crate::error::WritResult<(Vec<String>, Vec<String>)> {
    let mut paths: Vec<&str> = candidates
        .iter()
        .filter_map(|id| a.relied.get(id))
        .flat_map(|m| m.keys().map(String::as_str))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let Some(now) = head_oids(repo, &paths) else {
        return Ok((Vec::new(), candidates.to_vec()));
    };
    let changed: Vec<String> = paths
        .iter()
        .filter(|p| a.oids.get(**p) != now.get(**p))
        .map(|p| p.to_string())
        .collect();
    let blobs = repo.git_head_blobs(&changed)?;
    let mut have: HashMap<&str, HashMap<u64, usize>> = HashMap::new();
    for p in &changed {
        let mut m = HashMap::new();
        if let Some(b) = blobs.get(p) {
            for l in String::from_utf8_lossy(b).lines() {
                *m.entry(line_key(l)).or_default() += 1;
            }
        }
        have.insert(p.as_str(), m);
    }
    let (mut carry, mut redo) = (Vec::new(), Vec::new());
    for id in candidates {
        let Some(m) = a.relied.get(id) else {
            redo.push(id.clone());
            continue;
        };
        let ok = m.iter().all(|(p, lines)| {
            let Some(h) = have.get(p.as_str()) else {
                return true; // same blob as at the anchor
            };
            let was = a.oids.get(p).map(String::as_str).unwrap_or("");
            let is = now.get(p).map(String::as_str).unwrap_or("");
            // Existence changed: statuses (deleted, ignored) may change.
            (was.is_empty() == is.is_empty())
                && lines
                    .iter()
                    .all(|(k, n)| h.get(k).copied().unwrap_or(0) >= *n)
        });
        if ok {
            carry.push(id.clone());
        } else {
            redo.push(id.clone());
        }
    }
    Ok((carry, redo))
}

// ── Survival tier (`writ doctor --survival`, before finish, on watch) ──

/// Cache of the last survival tier run, `.writ/survival_cache.json`.
pub const SURVIVAL_CACHE_FILE: &str = "survival_cache.json";

/// Doctor check id of the survival tier.
pub const CHECK_SURVIVAL: &str = "survival";

/// The last survival tier run and the last green one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurvivalCache {
    /// writ version that wrote it; another version's cache is ignored.
    pub version: String,
    /// The state the run saw: seal set, spec records, audited files' stat.
    pub key: String,
    /// Paths the run audited (their stat is part of `key`).
    pub paths: Vec<String>,
    /// Newest seal when the run happened.
    pub newest_seal: Option<String>,
    /// No lost line and no sealed deletion undone.
    pub green: bool,
    /// The run's findings (red: lost lines; yellow: files git ignores).
    pub findings: Vec<crate::doctor::DoctorFinding>,
    /// Lost lines in the run.
    pub lost: usize,
    /// Info notes (finding 111): sealed paths both git and writ ignore.
    /// Never findings; never affect green or "safe to finish".
    #[serde(default)]
    pub info: Vec<String>,
    /// Newest seal at the last green run, and that seal's time (the bound
    /// of the next run).
    pub last_green: Option<String>,
    pub last_green_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Wall time of the run and how many specs it audited.
    pub elapsed_ms: u64,
    pub specs_audited: usize,
    /// Finding 136: specs whose audit produced a finding or an info note.
    /// The next incremental run audits them again whatever the bound, so a
    /// note that exists on the store exists for both tiers.
    #[serde(default)]
    pub noted_specs: Vec<String>,
    /// Hash of the root ignore files the run saw; a change means notes on
    /// long-committed specs may appear or go, so the next run is full.
    #[serde(default)]
    pub ignore_key: String,
    /// Finding 260: BLAKE3 of `survival_anchor.json` as this run left it.
    /// The anchor counts only while this matches, so removing the cache
    /// forces a full run; the fast tier never opens the anchor file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub anchor_key: String,
}

/// Finding 136: the root ignore files (`.gitignore`, `.writignore`,
/// `.git/info/exclude`) as one hash.
fn ignore_key(repo: &crate::Repository) -> String {
    let mut h = blake3::Hasher::new();
    for f in [".gitignore", ".writignore", ".git/info/exclude"] {
        h.update(f.as_bytes());
        match std::fs::read(repo.root().join(f)) {
            Ok(b) => h.update(&b),
            Err(_) => h.update(b"absent"),
        };
    }
    h.finalize().to_hex().to_string()
}

impl SurvivalCache {
    fn path(repo: &crate::Repository) -> std::path::PathBuf {
        repo.writ_dir().join(SURVIVAL_CACHE_FILE)
    }

    /// The cache on disk, if this writ version wrote it.
    pub fn load(repo: &crate::Repository) -> Option<Self> {
        let bytes = std::fs::read(Self::path(repo)).ok()?;
        let c: Self = serde_json::from_slice(&bytes).ok()?;
        (c.version == env!("CARGO_PKG_VERSION")).then_some(c)
    }

    fn save(&self, repo: &crate::Repository) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = crate::fsutil::write_advisory(&Self::path(repo), &bytes);
        }
    }

    /// True when the state the run saw is the current state.
    pub fn is_current(&self, repo: &crate::Repository) -> bool {
        state_key(repo, &self.paths).is_some_and(|k| k == self.key)
    }
}

/// What the fast tier says about survival, from the cache alone (no audit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurvivalState {
    /// The tier never ran here (or this writ version never ran it).
    NotRun,
    /// The last run is green and nothing changed since. `notes`: yellow
    /// findings (sealed files git ignores).
    Green { seal: String, notes: usize },
    /// The last run found losses and nothing changed since.
    Red { lost: usize, seal: Option<String> },
    /// Something changed since the last run.
    Stale { last_green: Option<String> },
}

impl SurvivalState {
    /// From the cache, re-checking its key against the current state.
    pub fn current(repo: &crate::Repository) -> Self {
        let Some(c) = SurvivalCache::load(repo) else {
            return Self::NotRun;
        };
        if !c.is_current(repo) {
            return Self::Stale {
                last_green: c.last_green,
            };
        }
        let notes = c.findings.len();
        match (c.green, c.newest_seal) {
            (true, Some(seal)) => Self::Green { seal, notes },
            // Finding 274: a green run on a store with no seal at all.
            (true, None) => Self::Green {
                seal: String::new(),
                notes,
            },
            (false, seal) => Self::Red { lost: c.lost, seal },
        }
    }

    /// The headline suffix after the fast-tier part.
    pub fn note(&self) -> String {
        const RUN: &str = "run `writ doctor --survival`";
        match self {
            Self::NotRun => format!("survival not run; {RUN}"),
            Self::Green { seal, notes: 0 } if seal.is_empty() => {
                "survival green; no seal in the store yet".to_string()
            }
            Self::Green { seal, notes: 0 } => format!("survival green as of {}", short(seal)),
            Self::Green { seal, notes } if seal.is_empty() => format!(
                "survival green with {notes} note(s); no seal in the store yet; a person decides"
            ),
            Self::Green { seal, notes } => format!(
                "survival green as of {} with {notes} note(s); a person decides",
                short(seal)
            ),
            Self::Red { lost: 0, seal } => format!(
                "survival red: the merge finish would commit has an unresolved conflict{}; {RUN}",
                seal.as_deref()
                    .map(|s| format!(" as of {}", short(s)))
                    .unwrap_or_default()
            ),
            Self::Red { lost, seal } => format!(
                "survival red: {lost} sealed line(s) lost{}; {RUN}",
                seal.as_deref()
                    .map(|s| format!(" as of {}", short(s)))
                    .unwrap_or_default()
            ),
            Self::Stale {
                last_green: Some(s),
            } => format!(
                "survival last green as of {}, store changed since; {RUN}",
                short(s)
            ),
            Self::Stale { last_green: None } => {
                format!("survival not green since the store changed; {RUN}")
            }
        }
    }

    /// `survival_last_green` for the report: the seal of the last green
    /// run, whatever happened since.
    pub fn last_green(repo: &crate::Repository) -> Option<String> {
        SurvivalCache::load(repo).and_then(|c| c.last_green)
    }

    pub fn is_green(&self) -> bool {
        matches!(self, Self::Green { .. })
    }

    /// Green with no finding at all: the survival half of "safe to finish".
    pub fn is_safe(&self) -> bool {
        matches!(self, Self::Green { notes: 0, .. })
    }
}

fn short(id: &str) -> &str {
    &id[..12.min(id.len())]
}

/// The state a survival result depends on: the seal set, the spec records
/// and the audited files (stat only). `None` when the store cannot be read.
pub fn state_key(repo: &crate::Repository, paths: &[String]) -> Option<String> {
    let mut h = blake3::Hasher::new();
    let mut seal_ids: Vec<String> = std::fs::read_dir(repo.writ_dir().join("seals"))
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    seal_ids.sort();
    for id in &seal_ids {
        h.update(id.as_bytes());
        h.update(b"\n");
    }
    let mut specs: Vec<(String, u64, i128)> = std::fs::read_dir(repo.writ_dir().join("specs"))
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((
                e.file_name().to_string_lossy().into_owned(),
                m.len(),
                mtime(&m),
            ))
        })
        .collect();
    specs.sort();
    for (name, len, t) in &specs {
        h.update(format!("s {name} {len} {t}\n").as_bytes());
    }
    for a in accepted_removals(repo) {
        h.update(format!("a {a}\n").as_bytes());
    }
    // Finding 260: a moved git HEAD or a changed ignore file is a change.
    h.update(format!("i {}\n", ignore_key(repo)).as_bytes());
    // Sprint 12 item 2 (design section 3 rules 4 and 6): the key is main's,
    // whichever checkout asks, and covers the audited paths in every git
    // worktree too, so an edit in a worktree is a change.
    let main_root = repo
        .worktree()
        .map(|w| w.main_root.clone())
        .unwrap_or_else(|| repo.root().to_path_buf());
    h.update(format!("g {}\n", git_head_key(&main_root)).as_bytes());
    let mut roots = vec![main_root];
    roots.extend(worktree_roots(repo));
    for (i, root) in roots.iter().enumerate() {
        if i > 0 {
            h.update(format!("w {}\n", root.display()).as_bytes());
        }
        for p in paths {
            match std::fs::metadata(root.join(p)) {
                Ok(m) => h.update(format!("f {p} {} {}\n", m.len(), mtime(&m)).as_bytes()),
                Err(_) => h.update(format!("f {p} absent\n").as_bytes()),
            };
        }
    }
    Some(h.finalize().to_hex().to_string())
}

/// The roots of the store's git worktree workspaces whose path exists,
/// sorted (rule 4: their files are audited for their open specs).
fn worktree_roots(repo: &crate::Repository) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(repo.writ_dir().join("workspaces")) else {
        return Vec::new();
    };
    let mut out: Vec<std::path::PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            crate::workspace::WorkspaceConfig::load(
                repo.writ_dir(),
                &e.file_name().to_string_lossy(),
            )
        })
        .filter(|c| c.is_git_worktree())
        .map(|c| std::path::PathBuf::from(c.path))
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// Finding 260: git's HEAD commit as text, read from the files (no git
/// library, the fast tier reads it): HEAD, the ref it names, or that ref's
/// line in packed-refs. "absent" without a git directory.
fn git_head_key(root: &std::path::Path) -> String {
    let mut dir = Some(root);
    let git = loop {
        let Some(d) = dir else {
            return "absent".to_string();
        };
        let g = d.join(".git");
        if g.is_dir() {
            break g;
        }
        if let Ok(t) = std::fs::read_to_string(&g) {
            if let Some(p) = t.trim().strip_prefix("gitdir:") {
                break d.join(p.trim());
            }
        }
        dir = d.parent();
    };
    let Ok(head) = std::fs::read_to_string(git.join("HEAD")) else {
        return "absent".to_string();
    };
    let head = head.trim();
    let Some(r) = head.strip_prefix("ref:").map(str::trim) else {
        return head.to_string();
    };
    // A linked worktree keeps its refs in the common directory.
    let common = std::fs::read_to_string(git.join("commondir"))
        .map(|c| git.join(c.trim()))
        .unwrap_or_else(|_| git.clone());
    for base in [&git, &common] {
        if let Ok(t) = std::fs::read_to_string(base.join(r)) {
            return format!("{r} {}", t.trim());
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).unwrap_or_default();
    let line = packed
        .lines()
        .find(|l| l.split_whitespace().nth(1) == Some(r))
        .unwrap_or("unborn");
    format!("{r} {line}")
}

fn mtime(m: &std::fs::Metadata) -> i128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i128)
}

/// Result of one survival tier run.
#[derive(Debug, Clone)]
pub struct TierRun {
    pub cache: SurvivalCache,
    /// Served from the cache (nothing changed since the last run).
    pub cached: bool,
    pub report: Option<AuditReport>,
    /// Finding 260: which run this was, and why a full one.
    pub run: SurvivalRun,
}

/// Finding 260: the kind of survival run doctor made (`survival_run` in
/// `writ doctor --survival --format json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurvivalRun {
    /// `"cached"`, `"incremental"` or `"full"`.
    pub kind: String,
    /// Why the run was full; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

impl SurvivalRun {
    fn new(kind: &str, reason: impl Into<String>) -> Self {
        Self {
            kind: kind.to_string(),
            reason: reason.into(),
        }
    }

    /// The human line: "survival run: incremental", "survival run: full (why)".
    pub fn describe(&self) -> String {
        match self.reason.as_str() {
            "" => format!("survival run: {}", self.kind),
            r => format!("survival run: {} ({r})", self.kind),
        }
    }
}

/// Every seal the store's history reaches, and the ids of seals it names
/// that the store no longer holds (finding 261: after `gc run --committed`):
/// [`crate::Repository::log_all_with_missing`] (finding 262 made the two one
/// walk) for the active workspace, then every other workspace's HEAD, spec
/// heads and archived tips (sprint 12 item 2, design section 3 rule 5:
/// seals made in a git worktree live on that worktree's workspace chain,
/// and survival must see the same history from whichever checkout runs).
pub fn store_seals(repo: &crate::Repository) -> crate::error::WritResult<(Vec<Seal>, Vec<String>)> {
    use crate::error::WritError;
    let (mut all, mut missing) = repo.log_all_with_missing()?;
    let ws_root = repo.writ_dir().join("workspaces");
    let Ok(entries) = std::fs::read_dir(&ws_root) else {
        return Ok((all, missing));
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != repo.active_workspace())
        .collect();
    if names.is_empty() {
        return Ok((all, missing));
    }
    names.sort();
    let mut seen: HashSet<String> = all.iter().map(|s| s.id.clone()).collect();
    seen.extend(missing.iter().cloned());
    let tip = |p: std::path::PathBuf| -> Option<String> {
        let t = std::fs::read_to_string(p).ok()?;
        let t = t.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    for name in names {
        let dir = ws_root.join(&name);
        let mut tips: Vec<String> = Vec::new();
        tips.extend(tip(dir.join("HEAD")));
        if let Ok(heads) = std::fs::read_dir(dir.join("heads")) {
            let mut h: Vec<std::path::PathBuf> = heads
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| !p.to_string_lossy().ends_with(".tmp"))
                .collect();
            h.sort();
            tips.extend(h.into_iter().filter_map(tip));
        }
        if let Ok(t) = std::fs::read_to_string(dir.join("merged-heads")) {
            tips.extend(
                t.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from),
            );
        }
        for start in tips {
            let mut current = Some(start);
            while let Some(id) = current {
                if !seen.insert(id.clone()) {
                    break;
                }
                match repo.load_seal(&id) {
                    Ok(seal) => {
                        current = seal.parent.clone();
                        all.push(seal);
                    }
                    Err(WritError::ObjectNotFound(_)) => {
                        missing.push(id);
                        break;
                    }
                    // Another workspace's unreadable record ends that walk
                    // only; this checkout's history was read above.
                    Err(_) => break,
                }
            }
        }
    }
    all.sort_by_key(|s| std::cmp::Reverse(s.timestamp));
    missing.sort();
    missing.dedup();
    Ok((all, missing))
}

/// A seal `gc run --committed` archived, as `.writ/gc-log.jsonl` records it.
#[derive(Debug, Clone, Deserialize)]
pub struct GcArchived {
    pub id: String,
    #[serde(default)]
    pub spec_id: Option<String>,
    #[serde(default)]
    pub timestamp: Option<chrono::DateTime<chrono::Utc>>,
}

/// Every record in `.writ/gc-log.jsonl`; a line that cannot be read names
/// nothing.
pub fn gc_archived(repo: &crate::Repository) -> Vec<GcArchived> {
    std::fs::read_to_string(repo.writ_dir().join("gc-log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<GcArchived>(l).ok())
        .collect()
}

/// Ruling on 261 and 262: ids of seals `gc run --committed` archived.
pub fn gc_archived_ids(repo: &crate::Repository) -> HashSet<String> {
    gc_archived(repo).into_iter().map(|a| a.id).collect()
}

/// Finding 271: a spec some of whose seals gc archived.
#[derive(Debug, Clone)]
struct GcSpec {
    /// Every seal of the spec is gc archived.
    all: bool,
    /// The newest gc archived seal of the spec.
    newest: String,
    /// How many more of its seals gc archived.
    more: usize,
}

/// Finding 271: specs with seals gc archived (gone from the store and
/// recorded in gc-log.jsonl).
fn gc_specs(
    specs: &[crate::spec::Spec],
    archived: &[GcArchived],
    on_disk: &HashSet<&str>,
) -> std::collections::BTreeMap<String, GcSpec> {
    let by_id: HashMap<&str, &GcArchived> = archived.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut out = std::collections::BTreeMap::new();
    for spec in specs.iter().filter(|s| !s.sealed_by.is_empty()) {
        let gone: Vec<&GcArchived> = spec
            .sealed_by
            .iter()
            .filter(|id| !on_disk.contains(id.as_str()))
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect();
        let Some(newest) = gone
            .iter()
            .max_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| a.id.cmp(&b.id)))
        else {
            continue;
        };
        out.insert(
            spec.id.clone(),
            GcSpec {
                all: gone.len() == spec.sealed_by.len(),
                newest: newest.id.clone(),
                more: gone.len() - 1,
            },
        );
    }
    out
}

/// A git blob by id; None without git or when git no longer has it.
#[cfg(feature = "bridge")]
fn git_blob(repo: &crate::Repository, oid: &str) -> Option<Vec<u8>> {
    let g = git2::Repository::discover(repo.root()).ok()?;
    let blob = g.find_blob(git2::Oid::from_str(oid).ok()?).ok()?;
    Some(blob.content().to_vec())
}
#[cfg(not(feature = "bridge"))]
fn git_blob(_repo: &crate::Repository, _oid: &str) -> Option<Vec<u8>> {
    None
}

fn key_counts(b: &[u8]) -> HashMap<u64, usize> {
    let mut m = HashMap::new();
    for l in String::from_utf8_lossy(b).lines() {
        *m.entry(line_key(l)).or_default() += 1;
    }
    m
}

/// Finding 271: judge a committed spec whose seals gc archived against the
/// lines the anchor recorded it relied on. A line HEAD holds fewer copies
/// of than the anchor saw is lost, unless a seal in the store removed it
/// while its recorded base held it. The text comes from the blob the
/// anchor recorded for the path; when that blob cannot be read the loss is
/// a count (line 0, no text).
fn judge_from_anchor(
    repo: &crate::Repository,
    a: &SurvivalAnchor,
    spec_id: &str,
    g: &GcSpec,
    history: &[Seal],
) -> crate::error::WritResult<Vec<FileSurvival>> {
    let Some(relied) = a.relied.get(spec_id) else {
        return Ok(Vec::new());
    };
    let paths: Vec<String> = relied.keys().cloned().collect();
    let head = repo.git_head_blobs(&paths)?;
    let mut out = Vec::new();
    for (path, lines) in relied {
        let now = head.get(path).map(|b| key_counts(b)).unwrap_or_default();
        let mut missing: Vec<(u64, usize)> = lines
            .iter()
            .filter_map(|(k, n)| {
                let have = now.get(k).copied().unwrap_or(0);
                (have < *n).then_some((*k, n - have))
            })
            .collect();
        if missing.is_empty() {
            out.push(FileSurvival {
                path: path.clone(),
                seal_id: g.newest.clone(),
                status: FileAuditStatus::Checked,
                checked: lines.iter().map(|(_, n)| n).sum(),
                skipped: 0,
                earlier: Default::default(),
                lost: Vec::new(),
                superseded: Vec::new(),
                captured: Vec::new(),
                relied: Vec::new(),
            });
            continue;
        }
        // Removal evidence: a seal whose recorded base held the line and
        // whose new version holds fewer copies (or deleted the file).
        let mut removed: HashSet<u64> = HashSet::new();
        for seal in history {
            for c in seal.changes.iter().filter(|c| &c.path == path) {
                let Some(old) = c.old_hash.as_deref() else {
                    continue;
                };
                let Ok(old) = repo.object_content(old) else {
                    continue;
                };
                let old = key_counts(&old);
                let new = match c.new_hash.as_deref() {
                    Some(h) => repo
                        .object_content(h)
                        .map(|b| key_counts(&b))
                        .unwrap_or_default(),
                    None => HashMap::new(),
                };
                for (k, _) in &missing {
                    if old.get(k).copied().unwrap_or(0) > new.get(k).copied().unwrap_or(0) {
                        removed.insert(*k);
                    }
                }
            }
        }
        missing.retain(|(k, _)| !removed.contains(k));
        // The text, from the blob the anchor recorded for the path.
        let text = a
            .oids
            .get(path)
            .filter(|o| !o.is_empty())
            .and_then(|o| git_blob(repo, o))
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        let mut lost = Vec::new();
        for (k, n) in &missing {
            let at: Vec<(usize, &str)> = text
                .as_deref()
                .map(|t| {
                    t.lines()
                        .enumerate()
                        .filter(|(_, l)| line_key(l) == *k)
                        .map(|(i, l)| (i + 1, l))
                        .collect()
                })
                .unwrap_or_default();
            for c in 0..*n {
                let (line, text) = at
                    .len()
                    .checked_sub(n - c)
                    .and_then(|i| at.get(i))
                    .map(|(i, l)| (*i, l.to_string()))
                    .unwrap_or((0, String::new()));
                lost.push(LostLine {
                    line,
                    text,
                    added_by: g.newest.clone(),
                    removed_by: None,
                    gc_more: Some(g.more),
                });
            }
        }
        lost.sort_by_key(|l| l.line);
        out.push(FileSurvival {
            path: path.clone(),
            seal_id: g.newest.clone(),
            status: FileAuditStatus::Checked,
            checked: lines.iter().map(|(_, n)| n).sum(),
            skipped: 0,
            earlier: Default::default(),
            lost,
            superseded: Vec::new(),
            captured: Vec::new(),
            relied: Vec::new(),
        });
    }
    Ok(out)
}

/// Finding 260: the anchor of the last green, note free run, or why it
/// cannot vouch for anything now (the reason of the forced full run).
fn usable_anchor(
    repo: &crate::Repository,
    prev: Option<&SurvivalCache>,
    ignores: &str,
    accepted: &[String],
    seals_now: &[String],
    committed_now: &[String],
    has_head: bool,
    gc_known: &HashSet<String>,
) -> Result<SurvivalAnchor, String> {
    let Some(prev) = prev else {
        return Err(if SurvivalCache::path(repo).exists() {
            "the survival cache is from another writ version".to_string()
        } else {
            "no survival cache".to_string()
        });
    };
    if prev.anchor_key.is_empty() {
        return Err("no anchor: no green run with no notes since the cache was made".to_string());
    }
    if !has_head {
        return Err("no git HEAD".to_string());
    }
    let Some(a) = SurvivalAnchor::load(repo, &prev.anchor_key) else {
        return Err("the anchor file is missing or does not match the cache".to_string());
    };
    if a.version != env!("CARGO_PKG_VERSION") {
        return Err("the anchor is from another writ version".to_string());
    }
    if a.ignore_key != ignores {
        return Err("the ignore files changed".to_string());
    }
    if a.accepted != accepted {
        return Err("the accepted removals changed".to_string());
    }
    let now: HashSet<&str> = seals_now.iter().map(String::as_str).collect();
    // A seal gc archived (gc-log.jsonl) is known: its spec was committed,
    // and the anchor's record of what that spec relied on still holds. Only
    // a seal gone for no recorded reason voids the anchor.
    let gone = a
        .seals
        .iter()
        .filter(|x| !now.contains(x.as_str()) && !gc_known.contains(x.as_str()))
        .count();
    if gone > 0 {
        return Err(format!(
            "{gone} seal(s) the anchor saw are gone from the store and gc recorded no removal"
        ));
    }
    let now: HashSet<&str> = committed_now.iter().map(String::as_str).collect();
    if let Some(id) = a.committed.iter().find(|x| !now.contains(x.as_str())) {
        return Err(format!("spec {id} is no longer committed"));
    }
    Ok(a)
}

/// Finding 271: add the lines judged against the anchor to the report,
/// counting a line the spec's own audit already reported lost once.
fn merge_judged(report: &mut AuditReport, spec_id: &str, files: Vec<FileSurvival>) {
    if files.is_empty() {
        return;
    }
    let i = match report.specs.iter().position(|s| s.spec_id == spec_id) {
        Some(i) => i,
        None => {
            report.specs.push(SpecSurvival {
                spec_id: spec_id.to_string(),
                files: Vec::new(),
                checked: 0,
                lost: 0,
                superseded: 0,
            });
            report.specs.sort_by(|a, b| a.spec_id.cmp(&b.spec_id));
            report
                .specs
                .iter()
                .position(|s| s.spec_id == spec_id)
                .unwrap()
        }
    };
    let spec = &mut report.specs[i];
    for f in files {
        let (lost, checked) = match spec.files.iter_mut().find(|x| x.path == f.path) {
            Some(x) => {
                let had: HashSet<u64> = x.lost.iter().map(|l| line_key(&l.text)).collect();
                let new: Vec<LostLine> = f
                    .lost
                    .into_iter()
                    .filter(|l| l.line == 0 || !had.contains(&line_key(&l.text)))
                    .collect();
                let n = new.len();
                x.lost.extend(new);
                (n, 0)
            }
            None => {
                let n = f.lost.len();
                let c = f.checked;
                spec.files.push(f);
                (n, c)
            }
        };
        spec.lost += lost;
        spec.checked += checked;
        report.lost += lost;
        report.checked += checked;
    }
}

/// Run the survival tier: every spec not yet committed (against the
/// working tree) and every spec sealed or committed since the last green
/// result (committed ones against HEAD). Served from the cache when the
/// state it saw has not changed.
pub fn run_tier(repo: &crate::Repository) -> crate::error::WritResult<TierRun> {
    if let Some(main) = main_checkout(repo) {
        return run_tier(&main);
    }
    let prev = SurvivalCache::load(repo);
    if let Some(c) = prev.as_ref().filter(|c| c.is_current(repo)) {
        return Ok(TierRun {
            cache: c.clone(),
            cached: true,
            report: None,
            run: SurvivalRun::new("cached", ""),
        });
    }
    let started = std::time::Instant::now();
    let ignores = ignore_key(repo);
    let accepted = accepted_removals(repo);
    let specs = repo.list_specs()?;
    let committed_now: Vec<String> = {
        let mut v: Vec<String> = specs
            .iter()
            .filter(|s| s.commit_state != crate::spec::CommitState::Uncommitted)
            .map(|s| s.id.clone())
            .collect();
        v.sort();
        v
    };
    let seals_now = seal_ids_on_disk(repo).unwrap_or_default();
    let has_head = cfg!(feature = "bridge") && repo.git_head_blobs(&[]).is_ok();
    let gc_known = gc_archived_ids(repo);
    let anchor = usable_anchor(
        repo,
        prev.as_ref(),
        &ignores,
        &accepted,
        &seals_now,
        &committed_now,
        has_head,
        &gc_known,
    );
    let mut ids: Vec<String> = specs
        .iter()
        .filter(|s| s.commit_state == crate::spec::CommitState::Uncommitted)
        .filter(|s| !s.sealed_by.is_empty())
        .map(|s| s.id.clone())
        .collect();
    let mut carried: Vec<String> = Vec::new();
    let run = match &anchor {
        Err(why) => SurvivalRun::new("full", why.clone()),
        Ok(_) => SurvivalRun::new("incremental", ""),
    };
    let anchor = anchor.ok();
    match &anchor {
        None => {
            for s in &specs {
                if !ids.contains(&s.id) {
                    ids.push(s.id.clone());
                }
            }
        }
        Some(a) => {
            // Specs of seals the anchor did not see (by id, not by clock).
            let old: HashSet<&str> = a.seals.iter().map(String::as_str).collect();
            for sid in seals_now.iter().filter(|x| !old.contains(x.as_str())) {
                if let Ok(seal) = repo.load_seal(sid) {
                    if let Some(spec) = seal.spec_id {
                        if !ids.contains(&spec) && specs.iter().any(|s| s.id == spec) {
                            ids.push(spec);
                        }
                    }
                }
            }
            let was: HashSet<&str> = a.committed.iter().map(String::as_str).collect();
            for id in committed_now.iter().filter(|x| !was.contains(x.as_str())) {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            for id in prev.iter().flat_map(|c| c.noted_specs.iter()) {
                if !ids.contains(id) && specs.iter().any(|s| &s.id == id) {
                    ids.push(id.clone());
                }
            }
            let rest: Vec<String> = specs
                .iter()
                .filter(|s| !s.sealed_by.is_empty() && !ids.contains(&s.id))
                .map(|s| s.id.clone())
                .collect();
            let (carry, redo) = anchor_carry(repo, a, &rest)?;
            carried = carry;
            ids.extend(redo);
        }
    }
    ids.sort();
    let anchor_seals = seals_now;
    let against = if has_head {
        Against::Auto
    } else {
        Against::WorkingTree
    };
    // Committable specs are judged on the tree finish would commit, so the
    // tier and finish never disagree (finding 103); the rest per `against`.
    let committable: Vec<String> = specs
        .iter()
        .filter(|s| s.is_committable() && !s.sealed_by.is_empty() && ids.contains(&s.id))
        .map(|s| s.id.clone())
        .collect();
    let rest: Vec<String> = ids
        .iter()
        .filter(|id| !committable.contains(id))
        .cloned()
        .collect();
    let mut report = audit(repo, &rest, against)?;
    let mut escalations = Vec::new();
    if !committable.is_empty() {
        let (tree, conv) = finish_tree(repo, &committable)?;
        let mut fin = audit_finish(repo, &committable, &tree)?;
        // A file the merge escalates has no result finish would commit
        // (finish refuses at the merge): the escalation is the verdict.
        let escalated: HashSet<&str> = conv
            .escalations
            .iter()
            .map(|e| e.file_path.as_str())
            .collect();
        for spec in &mut fin.specs {
            spec.files.retain(|f| !escalated.contains(f.path.as_str()));
            spec.checked = spec.files.iter().map(|f| f.checked).sum();
            spec.lost = spec.files.iter().map(|f| f.lost.len()).sum();
            spec.superseded = spec.files.iter().map(|f| f.superseded.len()).sum();
        }
        report.checked += fin.specs.iter().map(|s| s.checked).sum::<usize>();
        report.lost += fin.specs.iter().map(|s| s.lost).sum::<usize>();
        report.superseded += fin.specs.iter().map(|s| s.superseded).sum::<usize>();
        report.skipped += fin.skipped;
        report.specs.extend(fin.specs);
        report.specs.sort_by(|a, b| a.spec_id.cmp(&b.spec_id));
        escalations = conv.escalations;
    }
    let (history, missing) = store_seals(repo)?;
    // Finding 271: a committed spec whose seals gc archived has nothing in
    // the store to audit. With an anchor that saw its lines, it is judged
    // against them; with none, it is named in a note on every run.
    let gc = {
        let on_disk: HashSet<&str> = anchor_seals.iter().map(String::as_str).collect();
        gc_specs(&specs, &gc_archived(repo), &on_disk)
    };
    let mut unjudged: Vec<String> = Vec::new();
    for (id, g) in &gc {
        if !committed_now.contains(id) {
            continue;
        }
        let seen = anchor.as_ref().filter(|a| a.relied.contains_key(id));
        match seen {
            Some(a) if ids.contains(id) => {
                let files = judge_from_anchor(repo, a, id, g, &history)?;
                merge_judged(&mut report, id, files);
            }
            Some(_) => {}
            None if g.all => unjudged.push(id.clone()),
            None => {}
        }
    }
    // Finding 274: when gc removed every seal the history reaches, the run
    // is dated by the newest seal still in the store, so a run that happened
    // never reads as "not run".
    let newest = history.into_iter().max_by_key(|s| s.timestamp).or_else(|| {
        anchor_seals
            .iter()
            .filter_map(|id| repo.load_seal(id).ok())
            .max_by_key(|s| s.timestamp)
    });
    let mut paths: Vec<String> = report
        .specs
        .iter()
        .flat_map(|s| s.files.iter().map(|f| f.path.clone()))
        .collect();
    paths.sort();
    paths.dedup();
    // Escalations first: finish refuses on them before any line check.
    let mut findings = escalation_findings(repo, &escalations);
    findings.extend(self::findings(repo, &report));
    let green = report.is_green() && escalations.is_empty();
    // Finding 136: a run with notes is not a bound for the next one, or an
    // incremental run drops the specs that carry them and reads clean.
    let (last_green, last_green_at) = if green && findings.is_empty() {
        (
            newest.as_ref().map(|s| s.id.clone()),
            newest.as_ref().map(|s| s.timestamp),
        )
    } else {
        (
            prev.as_ref().and_then(|c| c.last_green.clone()),
            prev.as_ref().and_then(|c| c.last_green_at),
        )
    };
    let mut info = info_notes(&report);
    // Finding 261: a seal the history names but the store no longer holds
    // is a note on the verdict, never a crash. Ruling on 262: one gc
    // archived (gc-log.jsonl) is known and only a note; one gone for no
    // recorded reason means something was not checked.
    let (known, unexplained): (Vec<&String>, Vec<&String>) = missing
        .iter()
        .partition(|id| gc_known.contains(id.as_str()));
    if !known.is_empty() {
        info.push(format!(
            "{} seal(s) removed by `gc run --committed` (recorded in .writ/gc-log.jsonl) are not in the store; survival checked the seals that remain",
            known.len()
        ));
    }
    if !unjudged.is_empty() {
        info.push(format!(
            "{} specs' seals are gc archived; their lines were not checked",
            unjudged.len()
        ));
    }
    if !unexplained.is_empty() {
        info.push(format!(
            "{} seal(s) named in the seal history are not in the store and gc recorded no removal; survival checked the seals that remain",
            unexplained.len()
        ));
    }
    // CC ruling 260: a note that means something was not checked blocks the
    // anchor (a verdict that skipped a path has nothing reliable to record);
    // an attribution note would not. Every survival_info kind today is a
    // "not checked" kind: a sealed path git and writ both ignore (111) and
    // seals gone with no gc record (261), except the note on seals gc
    // archived, which is known and does not block it (ruling on 262).
    // Attribution ("sealed earlier under <spec>",
    // "in the file before the spec", blank) lives in the survival line of
    // finish and the receipt, never in survival_info.
    let unchecked = !info_notes(&report).is_empty() || !unexplained.is_empty();
    // A green run with no notes writes a new anchor; any other run keeps
    // the previous one (still valid: everything since is audited again).
    let mut anchor_key = match (&anchor, &prev) {
        (Some(_), Some(c)) => c.anchor_key.clone(),
        _ => String::new(),
    };
    if green && findings.is_empty() && !unchecked {
        anchor_key = String::new();
    }
    if green && findings.is_empty() && !unchecked && against == Against::Auto {
        let mut relied = std::collections::BTreeMap::new();
        if let Some(a) = &anchor {
            for id in &carried {
                if let Some(m) = a.relied.get(id) {
                    relied.insert(id.clone(), m.clone());
                }
            }
        }
        let comm: HashSet<&str> = committed_now.iter().map(String::as_str).collect();
        for sp in report
            .specs
            .iter()
            .filter(|s| comm.contains(s.spec_id.as_str()))
        {
            let m: std::collections::BTreeMap<String, Vec<(u64, usize)>> = sp
                .files
                .iter()
                .map(|f| (f.path.clone(), f.relied.clone()))
                .collect();
            relied.insert(sp.spec_id.clone(), m);
        }
        // Finding 271: a spec with gc archived seals keeps the lines an
        // earlier anchor saw (its own audit can no longer see them); one
        // no anchor saw is recorded as unjudged, with no lines.
        for (id, g) in &gc {
            match anchor.as_ref().and_then(|a| a.relied.get(id)) {
                Some(prev) => {
                    let e = relied.entry(id.clone()).or_default();
                    for (path, lines) in prev {
                        let cur = e.entry(path.clone()).or_default();
                        for (k, n) in lines {
                            match cur.iter_mut().find(|(ck, _)| ck == k) {
                                Some(c) => c.1 = c.1.max(*n),
                                None => cur.push((*k, *n)),
                            }
                        }
                    }
                }
                None if g.all => {
                    relied.remove(id);
                }
                None => {}
            }
        }
        let mut paths: Vec<&str> = relied
            .values()
            .flat_map(|m| m.keys().map(String::as_str))
            .collect();
        paths.sort_unstable();
        paths.dedup();
        if let Some(oids) = head_oids(repo, &paths) {
            anchor_key = SurvivalAnchor {
                version: env!("CARGO_PKG_VERSION").to_string(),
                ignore_key: ignores.clone(),
                accepted: accepted.clone(),
                seals: anchor_seals.clone(),
                committed: committed_now.clone(),
                oids: oids.into_iter().collect(),
                relied,
                unjudged: unjudged.clone(),
            }
            .save(repo);
        }
    }
    // A spec produced a note when one of its files has lost, captured,
    // deleted-but-present or ignored status: the inputs of `findings` and
    // `info_notes`.
    let noted_specs: Vec<String> = report
        .specs
        .iter()
        .filter(|s| {
            s.files.iter().any(|f| {
                !f.lost.is_empty()
                    || !f.captured.is_empty()
                    || matches!(
                        f.status,
                        FileAuditStatus::DeletedButPresent
                            | FileAuditStatus::IgnoredByGit
                            | FileAuditStatus::IgnoredByGitAndWrit
                    )
            })
        })
        .map(|s| s.spec_id.clone())
        .collect();
    let cache = SurvivalCache {
        info,
        version: env!("CARGO_PKG_VERSION").to_string(),
        key: state_key(repo, &paths).unwrap_or_default(),
        paths,
        newest_seal: newest.map(|s| s.id),
        green,
        findings,
        // Finding 108: the count the headline shows is the lines the red
        // findings name: the audit's plus each merge loss's.
        lost: report.lost
            + escalations
                .iter()
                .filter(|e| e.conflict_class == MERGE_LOSS_CLASS)
                .map(|e| escalation_lines(e).len().max(1))
                .sum::<usize>(),
        last_green,
        last_green_at,
        elapsed_ms: started.elapsed().as_millis() as u64,
        specs_audited: ids.len(),
        noted_specs,
        ignore_key: ignores,
        anchor_key,
    };
    cache.save(repo);
    Ok(TierRun {
        cache,
        cached: false,
        report: Some(report),
        run,
    })
}

/// Finding 111: one info line per sealed path that git and writ both
/// ignore (deduplicated across specs), naming the two exits.
pub fn info_notes(report: &AuditReport) -> Vec<String> {
    let mut by_path: std::collections::BTreeMap<&str, Vec<(&str, &str)>> = Default::default();
    for spec in &report.specs {
        for f in spec
            .files
            .iter()
            .filter(|f| f.status == FileAuditStatus::IgnoredByGitAndWrit)
        {
            by_path
                .entry(f.path.as_str())
                .or_default()
                .push((spec.spec_id.as_str(), f.seal_id.as_str()));
        }
    }
    by_path
        .into_iter()
        .map(|(path, sealed)| {
            let by: Vec<String> = sealed
                .iter()
                .map(|(spec, seal)| format!("spec '{spec}' seal {}", short(seal)))
                .collect();
            format!(
                "{path} was sealed ({}) but git and writ both ignore it now, so no finish can commit it. Either remove the ignore rule and seal the file (or its deletion), or leave it: the seal stays as history. To retire it without editing the ignore rules, delete the file and run `writ seal --paths {path}`",
                by.join(", ")
            )
        })
        .collect()
}

/// Path -> content finish would commit (`None`: a staged deletion).
pub type FinishTree = HashMap<String, Option<Vec<u8>>>;

/// The tree `writ finish` would commit for `spec_ids` (findings 103, 104):
/// each staged path's sealed content from the finish plan, overlaid with
/// the seal-tree convergence result finish materializes, as
/// `path -> content` (`None`: a staged deletion). Also the convergence
/// report: finish refuses on any escalation. Writes nothing (dry run).
pub fn finish_tree(
    repo: &crate::Repository,
    spec_ids: &[String],
) -> crate::error::WritResult<(FinishTree, crate::repo::SealTreeConvergenceReport)> {
    // Finding 110: a diagnostic never writes to the store; the dry run
    // merges the same way and stores nothing.
    let dry = repo.finalize_convergence_dry_run()?;
    let plan = repo.finish_plan(spec_ids)?;
    let mut tree = HashMap::new();
    for (path, hash) in &plan.stage {
        let content = match hash {
            Some(h) => Some(repo.object_content(h)?),
            None => None,
        };
        tree.insert(path.clone(), content);
    }
    for (path, hash) in &dry.report.shadow_results {
        if tree.contains_key(path) {
            tree.insert(path.clone(), Some(dry.content(repo, hash)?));
        }
    }
    Ok((tree, dry.report))
}

/// Finding 104: the convergence notices whose lines the merged result
/// actually holds. A notice says the lines "were kept"; when the content
/// finish commits lacks them (no merge result, or one without them), the
/// claim is false and the notice is dropped.
pub fn notices_that_hold<'r>(
    repo: &crate::Repository,
    report: &'r crate::repo::SealTreeConvergenceReport,
) -> Vec<&'r ConvergenceNotice> {
    report
        .notices
        .iter()
        .filter(|n| {
            let Some((_, hash)) = report.shadow_results.iter().find(|(p, _)| *p == n.path) else {
                return false;
            };
            let Ok(bytes) = repo.object_content(hash) else {
                return false;
            };
            let merged = String::from_utf8_lossy(&bytes);
            let have = counts(merged.lines());
            n.lines.iter().all(|l| have.contains_key(l.as_str()))
        })
        .collect()
}

/// Up to this many lost lines are quoted per finding.
pub const MAX_LINES_SHOWN: usize = 5;

/// One line naming a lost line and the seal that added it.
pub fn describe_lost(path: &str, l: &LostLine) -> String {
    // Finding 271: judged against the anchor; the adding seal was gc'd.
    if let Some(more) = l.gc_more {
        let what = if l.line == 0 {
            format!("{path}: a sealed line whose text could not be read")
        } else {
            format!("{path}:{} {:?}", l.line, l.text)
        };
        let more = if more > 0 {
            format!(", and {more} more")
        } else {
            String::new()
        };
        return format!(
            "{what} (its spec's seal {} removed by gc{more}; judged against the last green run)",
            short(&l.added_by)
        );
    }
    let mut s = format!(
        "{path}:{} {:?} (added by seal {}",
        l.line,
        l.text,
        short(&l.added_by)
    );
    if let Some(r) = &l.removed_by {
        s.push_str(&format!(
            ", removed by its own seal {}, which overrode the removal check",
            short(r)
        ));
    }
    s.push(')');
    s
}

/// Doctor findings for an audit: one red per (spec, file) with lost lines
/// or an undone sealed deletion; one yellow per sealed file git ignores.
pub fn findings(
    repo: &crate::Repository,
    report: &AuditReport,
) -> Vec<crate::doctor::DoctorFinding> {
    use crate::doctor::{DoctorFinding, Severity};
    let accepted = accepted_removals(repo);
    // Finding 136: a finish that committed the spec accepted its captured
    // overrides (a plain finish as much as `--accept-removals`): history.
    let committed: HashSet<String> = repo
        .list_specs()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| {
            matches!(
                s.commit_state,
                crate::spec::CommitState::Committed | crate::spec::CommitState::Pushed
            )
        })
        .map(|s| s.id)
        .collect();
    let mut out = Vec::new();
    for spec in &report.specs {
        let history = committed.contains(&spec.spec_id);
        for f in &spec.files {
            if !f.lost.is_empty() {
                let mut shown: Vec<String> = f
                    .lost
                    .iter()
                    .take(MAX_LINES_SHOWN)
                    .map(|l| describe_lost(&f.path, l))
                    .collect();
                if f.lost.len() > MAX_LINES_SHOWN {
                    shown.push(format!("and {} more", f.lost.len() - MAX_LINES_SHOWN));
                }
                out.push(DoctorFinding::new(
                    CHECK_SURVIVAL,
                    Severity::Red,
                    format!(
                        "{} sealed line(s) of spec '{}' are missing and no seal removed them: {}. Restore them (`writ show <seal> --diff` shows the original) and seal, or decide they go",
                        f.lost.len(),
                        spec.spec_id,
                        shown.join("; ")
                    ),
                    String::new(),
                    vec![f.path.clone()],
                ));
            }
            let mut captured: Vec<&CapturedLine> = f
                .captured
                .iter()
                .filter(|_| !history)
                .filter(|c| {
                    !accepted
                        .iter()
                        .any(|a| c.removed_by.starts_with(a.as_str()))
                })
                .collect();
            captured.sort_by(|a, b| a.removed_by.cmp(&b.removed_by));
            let mut i = 0;
            while i < captured.len() {
                let seal = captured[i].removed_by.clone();
                let group: Vec<&CapturedLine> = captured[i..]
                    .iter()
                    .take_while(|c| c.removed_by == seal)
                    .copied()
                    .collect();
                i += group.len();
                let c0 = group[0];
                let shown: Vec<String> = group
                    .iter()
                    .take(MAX_LINES_SHOWN)
                    .map(|c| {
                        format!(
                            "{}:{} {:?} (added by seal {})",
                            f.path,
                            c.line,
                            c.text,
                            short(&c.added_by)
                        )
                    })
                    .collect();
                out.push(DoctorFinding::new(
                    CHECK_SURVIVAL,
                    Severity::Yellow,
                    format!(
                        "override captured another spec's version: spec '{}' seal {} overrode the removal check on {} and recorded the content of spec '{}' (seal {}) in place of {} of its own line(s): {}{}. If that was meant, confirm it with `writ finish --accept-removals {}`; else restore the lines and seal",
                        spec.spec_id,
                        short(&seal),
                        f.path,
                        c0.other_spec,
                        short(&c0.other_seal),
                        group.len(),
                        shown.join("; "),
                        {
                            let more = if group.len() > MAX_LINES_SHOWN { format!("; and {} more", group.len() - MAX_LINES_SHOWN) } else { String::new() };
                            match &c0.moved {
                                Some(m) => format!("{more}; {} of {} reappeared in {}", m.reappeared, m.of, m.to.as_deref().unwrap_or("")),
                                None => more,
                            }
                        },
                        short(&seal),
                    ),
                    String::new(),
                    vec![f.path.clone()],
                ));
            }
            match f.status {
                FileAuditStatus::DeletedButPresent => out.push(DoctorFinding::new(
                    CHECK_SURVIVAL,
                    Severity::Red,
                    format!(
                        "spec '{}' sealed the deletion of {} (seal {}) but the file is back and no seal wrote it again",
                        spec.spec_id,
                        f.path,
                        short(&f.seal_id)
                    ),
                    String::new(),
                    vec![f.path.clone()],
                )),
                FileAuditStatus::IgnoredByGit => out.push(DoctorFinding::new(
                    CHECK_SURVIVAL,
                    Severity::Yellow,
                    format!(
                        "spec '{}' sealed {} (seal {}) but git ignores it ({}), so no finish can commit it: remove that ignore rule, or stop sealing the path",
                        spec.spec_id,
                        f.path,
                        short(&f.seal_id),
                        ignore_source(repo, &f.path)
                    ),
                    String::new(),
                    vec![f.path.clone()],
                )),
                _ => {}
            }
        }
    }
    out
}

/// The seal of `spec_id` that added `line` to `path`: the latest of the
/// spec's own seals of the path whose step (from its previous own
/// version) added it (finding 109). `None` when no own seal added it.
pub fn adding_seal(
    repo: &crate::Repository,
    spec_id: &str,
    path: &str,
    line: &str,
) -> crate::error::WritResult<Option<Seal>> {
    let mut seals = repo.spec_seals(spec_id)?;
    seals.reverse();
    let text = |h: &str| -> Option<String> {
        let b = repo.object_content(h).ok()?;
        (!crate::diff::is_binary(&b)).then(|| String::from_utf8_lossy(&b).into_owned())
    };
    let mut prev: Option<String> = None;
    let mut found = None;
    for seal in seals {
        let Some(change) = seal.changes.iter().find(|c| c.path == path) else {
            continue;
        };
        let old = prev
            .clone()
            .or_else(|| change.old_hash.as_deref().and_then(text))
            .unwrap_or_default();
        let new = change
            .new_hash
            .as_deref()
            .and_then(text)
            .unwrap_or_default();
        if additions(&old, &new).iter().any(|(_, l)| *l == line) {
            found = Some(seal.clone());
        }
        prev = Some(new);
    }
    Ok(found)
}

/// The lines a merge-loss escalation says would be lost.
pub fn escalation_lines(e: &super::PipelineEscalation) -> Vec<String> {
    e.right_content
        .as_deref()
        .map(|c| c.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Red findings for the seal-tree convergence escalations finish would
/// refuse on: a merge loss names each line, the seal that added it and its
/// spec, with the merge as the remover (finding 109); a conflict names the
/// file and specs.
fn escalation_findings(
    repo: &crate::Repository,
    escalations: &[super::PipelineEscalation],
) -> Vec<crate::doctor::DoctorFinding> {
    escalations
        .iter()
        .map(|e| {
            let message = if e.conflict_class == MERGE_LOSS_CLASS {
                let spec = &e.right_spec;
                let lines: Vec<String> = escalation_lines(e)
                    .iter()
                    .take(MAX_LINES_SHOWN)
                    .map(|l| {
                        let by = adding_seal(repo, spec, &e.file_path, l)
                            .ok()
                            .flatten()
                            .map(|s| format!("added by seal {} of spec '{spec}'", short(&s.id)))
                            .unwrap_or_else(|| format!("sealed by spec '{spec}'"));
                        format!("{}: {l:?} ({by})", e.file_path)
                    })
                    .collect();
                format!(
                    "{} sealed line(s) of spec '{spec}' would be lost by the merge finish would commit: {}. Restore them (`writ show <seal> --diff` shows the original) and seal, or resolve the merge (`writ converge-all --dry-run`)",
                    escalation_lines(e).len().max(1),
                    lines.join("; ")
                )
            } else {
                format!(
                    "the merge finish would commit has an unresolved conflict in {} (specs '{}' and '{}'): {}. Resolve it (`writ converge-all --dry-run` shows it) and seal",
                    e.file_path, e.left_spec, e.right_spec, e.reason
                )
            };
            crate::doctor::DoctorFinding::new(
                CHECK_SURVIVAL,
                crate::doctor::Severity::Red,
                message,
                String::new(),
                vec![e.file_path.clone()],
            )
        })
        .collect()
}

/// Seals whose captured removals a human confirmed with
/// `writ finish --accept-removals <seal>` (prefixes), in
/// `.writ/survival_accepted.json`.
pub const ACCEPTED_FILE: &str = "survival_accepted.json";

pub fn accepted_removals(repo: &crate::Repository) -> Vec<String> {
    std::fs::read(repo.writ_dir().join(ACCEPTED_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Record a human's confirmation of an override's captured removals
/// (`writ finish --accept-removals <seal>`). The seal must exist; the
/// stored id is the full one. Returns it.
pub fn accept_removals(repo: &crate::Repository, seal: &str) -> crate::error::WritResult<String> {
    let id = repo.resolve_seal_id(seal)?;
    let mut all = accepted_removals(repo);
    if !all.contains(&id) {
        all.push(id.clone());
        all.sort();
        crate::fsutil::atomic_write(
            &repo.writ_dir().join(ACCEPTED_FILE),
            &serde_json::to_vec_pretty(&all)?,
        )?;
    }
    Ok(id)
}

/// The rule that makes git ignore `path` (`.gitignore:54: bench/x/`),
/// from `git check-ignore -v`; a generic phrase when git cannot say.
fn ignore_source(repo: &crate::Repository, path: &str) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo.root())
        .args(["check-ignore", "-v", "--no-index", "--"])
        .arg(path)
        .output();
    out.ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let line = String::from_utf8_lossy(&o.stdout).into_owned();
            let rule = line.split('\t').next()?.trim().to_string();
            // "source:line:pattern" -> "source:line: pattern"
            let mut parts = rule.splitn(3, ':');
            let (src, n, pat) = (parts.next()?, parts.next()?, parts.next()?);
            Some(format!("{src}:{n}: {pat}"))
        })
        .unwrap_or_else(|| "a .gitignore rule".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convergence::{three_way_merge, FileMergeResult};

    // ── Ruling 177: a move into another path of the same seal ──────────

    fn move_seal(changes: &[(&str, Option<&str>, Option<&str>)]) -> Seal {
        let changes: Vec<serde_json::Value> = changes
            .iter()
            .map(|(p, old, new)| {
                serde_json::json!({"path": p, "change_type": "modified",
                    "old_hash": old, "new_hash": new})
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "ab3ce7352b73aaaa", "parent": null,
            "timestamp": "2026-10-14T21:00:00Z", "tree": "t",
            "agent": {"id": "alpha", "agent_type": "agent"},
            "spec_id": "sa", "status": "in-progress", "changes": changes,
            "verification": crate::seal::Verification::default(), "summary": "s"
        }))
        .unwrap()
    }

    fn texts<'a>(map: &'a [(&'a str, &'a str)]) -> impl FnMut(&Option<String>) -> String + 'a {
        move |h: &Option<String>| {
            h.as_deref()
                .and_then(|h| map.iter().find(|(k, _)| *k == h))
                .map(|(_, v)| v.to_string())
                .unwrap_or_default()
        }
    }

    /// Finding 214: the cached forms decide exactly what the per line forms
    /// did. Random small files over a small alphabet (copies, blanks, lines
    /// moving in and out), many seeds: `RemoverCheck::seen_removals` equals
    /// `informed_removals` filtered by `remover_saw`, and
    /// `SealStep::all_with_counts` equals `SealStep::all`.
    #[test]
    fn f214_cached_remover_check_matches_remover_saw() {
        let mut seed: u64 = 0x2140_0214;
        let mut rnd = move |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut text = |rnd: &mut dyn FnMut(u64) -> u64, from: &str| -> String {
            let mut lines: Vec<String> = from.lines().map(String::from).collect();
            for _ in 0..(1 + rnd(5)) {
                match rnd(3) {
                    0 if !lines.is_empty() => {
                        let i = rnd(lines.len() as u64) as usize;
                        lines.remove(i);
                    }
                    1 if !lines.is_empty() => {
                        let i = rnd(lines.len() as u64) as usize;
                        lines[i] = format!("x{}", rnd(30));
                    }
                    _ => {
                        let i = rnd(lines.len() as u64 + 1) as usize;
                        let l = if rnd(8) == 0 {
                            String::new()
                        } else {
                            format!("x{}", rnd(30))
                        };
                        lines.insert(i, l);
                    }
                }
            }
            lines.iter().map(|l| format!("{l}\n")).collect()
        };
        let mut compared = 0;
        for _ in 0..400 {
            let genesis_text = text(&mut rnd, "");
            let base = text(&mut rnd, &genesis_text);
            let mut versions = vec![base.clone()];
            for _ in 0..(1 + rnd(4)) {
                let next = text(&mut rnd, versions.last().unwrap());
                versions.push(next);
            }
            let steps: Vec<(&str, &str)> = versions
                .windows(2)
                .map(|w| (w[0].as_str(), w[1].as_str()))
                .collect();
            let in_base: HashSet<&str> = base.lines().collect();
            let genesis: HashSet<&str> = genesis_text.lines().collect();
            let check = RemoverCheck::new(&steps, &in_base, &genesis);
            let before: Vec<LineCounts<'_>> =
                steps.iter().map(|(p, _)| counts(p.lines())).collect();
            let kept: Vec<LineCounts<'_>> = steps.iter().map(|(_, n)| counts(n.lines())).collect();
            let a = SealStep::all(&steps, &in_base, Some(&genesis));
            let b = SealStep::all_with_counts(
                &steps,
                &before.iter().collect::<Vec<_>>(),
                &kept.iter().collect::<Vec<_>>(),
                &in_base,
                Some(&genesis),
            );
            for (x, y) in a.iter().zip(&b) {
                let mut xr = x.removed.clone();
                let mut yr = y.removed.clone();
                xr.sort_unstable();
                yr.sort_unstable();
                assert_eq!(
                    (&x.adds, &x.others, &x.kept, xr),
                    (&y.adds, &y.others, &y.kept, yr)
                );
            }
            for _ in 0..4 {
                let from = versions[rnd(versions.len() as u64) as usize].clone();
                let old = text(&mut rnd, &from);
                let new = text(&mut rnd, &old);
                let mut want: Vec<(&str, usize)> = informed_removals(&old, &new)
                    .into_iter()
                    .filter(|(l, _)| remover_saw(&old, &new, l, &steps, &in_base, &genesis))
                    .collect();
                let mut got = check.seen_removals(&old, &new);
                want.sort_unstable();
                got.sort_unstable();
                compared += want.len();
                assert_eq!(got, want, "old {old:?} new {new:?} versions {versions:?}");
            }
        }
        assert!(
            compared > 200,
            "the fixture exercises removals ({compared})"
        );
    }

    #[test]
    fn r177_all_lines_reappear_in_order_in_another_path_is_a_move() {
        let blobs = [("y0", "# y\n"), ("y1", "# y\ndef t():\n    assert a\n\n")];
        let seal = move_seal(&[("x", Some("x0"), Some("x1")), ("y", Some("y0"), Some("y1"))]);
        let m = move_check(&seal, "x", &["def t():", "    assert a", ""], texts(&blobs));
        assert!(m.full, "{m:?}");
        assert_eq!((m.reappeared, m.of, m.to.as_deref()), (3, 3, Some("y")));
    }

    #[test]
    fn r177_out_of_order_or_changed_lines_are_not_a_move() {
        let blobs = [("y0", ""), ("y1", "    assert a\ndef t():\n")];
        let seal = move_seal(&[("y", Some("y0"), Some("y1"))]);
        let m = move_check(&seal, "x", &["def t():", "    assert a"], texts(&blobs));
        assert!(!m.full, "reordered is not byte for byte in order: {m:?}");
        assert_eq!(m.reappeared, 2);
        let blobs = [("y0", ""), ("y1", "def t():\n    assert  a\n")];
        let m = move_check(&seal, "x", &["def t():", "    assert a"], texts(&blobs));
        assert!(!m.full);
        assert_eq!((m.reappeared, m.of), (1, 2), "partial: 1 of 2 reappeared");
    }

    #[test]
    fn r177_destination_must_be_in_the_same_seal_and_add_the_lines() {
        // Y already held the lines before this seal: nothing was added there.
        let blobs = [("y0", "def t():\n"), ("y1", "def t():\n")];
        let seal = move_seal(&[("y", Some("y0"), Some("y1"))]);
        let m = move_check(&seal, "x", &["def t():"], texts(&blobs));
        assert!(!m.full && m.reappeared == 0, "{m:?}");
        // No other path in the seal: no move.
        let seal = move_seal(&[("x", Some("x0"), Some("x1"))]);
        let m = move_check(&seal, "x", &["def t():"], texts(&[]));
        assert!(!m.full && m.to.is_none());
    }

    // ── Finding 69 allowances ───────────────────────────────────────────

    #[test]
    fn unmark_strips_one_annotation_and_keeps_indent() {
        assert_eq!(
            unmark("    #[ignore = \"flaky\"] fn t() {}").as_deref(),
            Some("    fn t() {}")
        );
        assert_eq!(
            unmark("@pytest.mark.skip(reason=\"x)\") def t():").as_deref(),
            Some("def t():")
        );
        assert_eq!(unmark("@skip def t():").as_deref(), Some("def t():"));
        assert_eq!(
            unmark("    \"test_x\",  # expected ignored until S.2").as_deref(),
            Some("    \"test_x\",")
        );
        assert_eq!(unmark("let a = 1; // todo").as_deref(), Some("let a = 1;"));
        assert_eq!(unmark("x = 1 /* why */").as_deref(), Some("x = 1"));
        // A comment marker inside a string is not a comment.
        assert_eq!(
            unmark("s = \"a # b\"  # real").as_deref(),
            Some("s = \"a # b\"")
        );
        assert_eq!(unmark("url = \"http://x\""), None);
    }

    #[test]
    fn standalone_markers_have_no_unmarked_form() {
        assert_eq!(unmark("#[ignore = \"not landed\"]"), None);
        assert_eq!(unmark("    #[ignore]"), None);
        assert_eq!(unmark("@pytest.mark.skip(reason=\"x\")"), None);
        assert_eq!(unmark("# just a comment"), None);
        assert_eq!(unmark("plain code"), None);
        assert_eq!(unmark(""), None);
        assert_eq!(unmark("user@example.com"), None);
    }

    #[test]
    fn un_ignore_adding_the_unmarked_form_is_not_a_loss() {
        // (c): the spec's marked entry is dropped and its un-marked form is
        // added elsewhere in the same seal, beside new (foreign) content.
        let base = "a\nb\nc\n";
        let last = "a\n    \"t\",  # ignored\nb\nc\n";
        let new = "a\nb\nNEWTEST\nc\n    \"t\",\n";
        assert!(own_line_loss("s", "f", base, last, &[], new, &[]).is_none());
    }

    #[test]
    fn dropping_the_marked_line_without_its_unmarked_form_is_a_loss() {
        // The coordinator's negative case: the marker is gone, nothing
        // un-marked was added. A stale rewrite looks exactly like this.
        let base = "a\nb\nc\n";
        let last = "a\n    \"t\",  # ignored\nb\n#[ignore = \"x\"]\nc\n";
        let new = "a\nb\nc\nNEWTEST\n";
        let l = own_line_loss("s", "f", base, last, &[], new, &[]).unwrap();
        assert_eq!(
            l.lines,
            vec![
                "    \"t\",  # ignored".to_string(),
                "#[ignore = \"x\"]".to_string()
            ]
        );
        // The un-marked form must be *added*: present already in the spec's
        // own last version does not count.
        let last2 = "a\n    \"t\",  # ignored\n    \"t\",\nb\n";
        let new2 = "a\n    \"t\",\nb\nTHEIRS\n";
        assert!(own_line_loss("s", "f", base, last2, &[], new2, &[]).is_some());
    }

    #[test]
    fn standalone_marker_on_own_test_is_excused_when_the_test_stays() {
        // Option B: the spec added the test and its marker; dropping the
        // marker while the test stays, beside new content, is an un-ignore.
        let base = "a\nb\n";
        let last = "a\n#[test]\n#[ignore = \"x\"]\nfn t() {}\nb\n";
        let new = "a\n#[test]\nfn t() {}\nb\nTHEIRS\n";
        assert!(own_line_loss("s", "f", base, last, &[], new, &[]).is_none());
        let py_last = "a\n@pytest.mark.skip(reason=\"x\")\ndef test_t():\nb\n";
        let py_new = "a\ndef test_t():\nb\nTHEIRS\n";
        assert!(own_line_loss("s", "f", base, py_last, &[], py_new, &[]).is_none());
        assert!(is_standalone_annotation("    #[ignore]"));
        assert!(is_standalone_annotation("@skip"));
        assert!(!is_standalone_annotation("#[ignore] fn t() {}"));
        assert!(!is_standalone_annotation("user@example.com"));
    }

    #[test]
    fn standalone_marker_drop_is_refused_without_the_annotated_own_line() {
        // Stale rewrite from before the spec's seal: test and marker gone.
        let base = "a\nb\n";
        let last = "a\n#[ignore = \"x\"]\nfn t() {}\nb\n";
        let stale = "a\nb\nTHEIRS\n";
        let l = own_line_loss("s", "f", base, last, &[], stale, &[]).unwrap();
        assert_eq!(
            l.lines,
            vec!["#[ignore = \"x\"]".to_string(), "fn t() {}".to_string()]
        );
        // The marker was the spec's only work on a base line: refused.
        let base2 = "a\nfn t() {}\nb\n";
        let last2 = "a\n#[ignore = \"x\"]\nfn t() {}\nb\n";
        let new2 = "a\nfn t() {}\nb\nTHEIRS\n";
        let l = own_line_loss("s", "f", base2, last2, &[], new2, &[]).unwrap();
        assert_eq!(l.lines, vec!["#[ignore = \"x\"]".to_string()]);
        // A marker annotating nothing (end of file, blank line) is not excused.
        let last3 = "a\nfn t() {}\nb\n#[ignore]\n";
        let new3 = "a\nTHEIRS\nfn t() {}\nb\n";
        assert!(own_line_loss("s", "f", base2, last3, &[], new3, &[]).is_some());
    }

    #[test]
    fn cross_spec_removal_excuses_per_copy() {
        // (a): another spec's seal removed two of the three markers.
        let base = "a\nb\n";
        let last = "a\nM\nM\nM\nb\n";
        let new = "a\nb\nTHEIRS\n";
        let mut excused = HashMap::new();
        excused.insert("M".to_string(), 2);
        let l = own_line_loss_excused("s", "f", base, last, &[], new, &[], &excused).unwrap();
        assert_eq!(l.lines, vec!["M".to_string()]);
        excused.insert("M".to_string(), 3);
        assert!(own_line_loss_excused("s", "f", base, last, &[], new, &[], &excused).is_none());
    }

    #[test]
    fn moved_block_beside_foreign_content_is_not_a_loss() {
        // (b) with foreign content present, so the check gets past the
        // capture-shape gate and must rely on content survival.
        let base = "a\nb\nc\nd\n";
        let last = "a\nN1\nN2\nb\nc\nd\n";
        let moved = "a\nb\nc\nTHEIRS\nN1\nN2\nd\n";
        assert!(own_line_loss("s", "f", base, last, &[], moved, &[]).is_none());
        let partial = "a\nb\nc\nTHEIRS\nN1\nd\n";
        let l = own_line_loss("s", "f", base, last, &[], partial, &[]).unwrap();
        assert_eq!(l.lines, vec!["N2".to_string()]);
    }

    fn numbered(n: usize) -> String {
        (0..n).map(|i| format!("line {i}\n")).collect()
    }

    fn edit(text: &str, line: usize, suffix: &str) -> String {
        text.lines()
            .enumerate()
            .map(|(i, l)| {
                if i == line {
                    format!("{l} {suffix}\n")
                } else {
                    format!("{l}\n")
                }
            })
            .collect()
    }

    fn sides(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(s, c)| (s.to_string(), c.to_string()))
            .collect()
    }

    #[test]
    fn disjoint_merge_passes() {
        let base = numbered(40);
        let a = edit(&base, 2, "A");
        let b = edit(&base, 30, "B");
        let FileMergeResult::Clean(merged) = three_way_merge(&base, &a, &b) else {
            panic!("disjoint edits conflicted");
        };
        let s = sides(&[("sa", &a), ("sb", &b)]);
        assert!(merge_losses("f", &base, &s, &merged, &[]).is_empty());
    }

    #[test]
    fn overlapping_merge_reports_conflict_and_covered_range_is_accepted() {
        let base = numbered(10);
        let a = edit(&base, 4, "A");
        let b = edit(&base, 4, "B");
        let FileMergeResult::Conflict(regions) = three_way_merge(&base, &a, &b) else {
            panic!("same-line edits merged cleanly");
        };
        let covered = conflict_spans(&regions);
        // The merge kept the left side for the conflicted region.
        let s = sides(&[("sa", &a), ("sb", &b)]);
        assert!(merge_losses("f", &base, &s, &a, &covered).is_empty());
        // Without the reported conflict, sb's line is a loss.
        let losses = merge_losses("f", &base, &s, &a, &[]);
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].spec, "sb");
        assert_eq!(losses[0].ranges, vec![(5, 5)]);
        assert_eq!(losses[0].lines, vec!["line 4 B".to_string()]);
    }

    #[test]
    fn conflict_elsewhere_does_not_cover_a_dropped_hunk() {
        let base = numbered(40);
        let a = edit(&edit(&base, 4, "A"), 30, "A30");
        let b = edit(&base, 4, "B");
        let FileMergeResult::Conflict(regions) = three_way_merge(&base, &a, &b) else {
            panic!("expected a conflict at line 4");
        };
        // A resolver that picks b wholesale drops a's line 30 hunk too.
        let s = sides(&[("sa", &a), ("sb", &b)]);
        let losses = merge_losses("f", &base, &s, &b, &conflict_spans(&regions));
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].spec, "sa");
        assert_eq!(losses[0].ranges, vec![(31, 31)]);
    }

    #[test]
    fn silently_dropped_hunk_is_a_loss() {
        let base = numbered(40);
        let a = edit(&base, 2, "A");
        let b = edit(&base, 30, "B");
        // The finding 42 output: b only.
        let s = sides(&[("sa", &a), ("sb", &b)]);
        let losses = merge_losses("shared.txt", &base, &s, &b, &[]);
        assert_eq!(losses.len(), 1);
        let l = &losses[0];
        assert_eq!(
            (l.kind, l.spec.as_str(), l.path.as_str()),
            (LossKind::Merge, "sa", "shared.txt")
        );
        assert_eq!(l.ranges, vec![(3, 3)]);
        let esc = l.to_escalation("merged");
        assert_eq!(esc.conflict_class, MERGE_LOSS_CLASS);
        assert_eq!(esc.right_spec, "sa");
        assert!(
            esc.file_path == "shared.txt" && esc.reason.starts_with("line 3"),
            "{}",
            esc.reason
        );
    }

    #[test]
    fn moved_addition_counts_as_lost_only_when_order_breaks() {
        let base = "a\nb\nc\n";
        let side = "a\nNEW\nb\nc\n";
        // Same lines, addition kept in place: fine.
        assert!(lost_additions(base, side, "a\nNEW\nb\nc\nX\n", &[]).is_empty());
        // Addition missing entirely.
        assert_eq!(lost_additions(base, side, "a\nb\nc\n", &[]), vec![1]);
    }

    #[test]
    fn ranges_group_consecutive_lines() {
        assert_eq!(to_ranges(&[2, 3, 4, 8]), vec![(3, 5), (9, 9)]);
        assert!(to_ranges(&[]).is_empty());
    }

    #[test]
    fn empty_inputs_do_not_panic() {
        assert!(lost_additions("", "", "", &[]).is_empty());
        assert_eq!(lost_additions("", "x\n", "", &[]), vec![0]);
        assert!(lost_additions("", " ", "0", &[BaseSpan::whole_file()]).is_empty());
    }

    #[test]
    fn own_line_revert_to_base_is_a_loss() {
        // Finding 42 variant B: a's final seal captures b's version from disk.
        let base = numbered(40);
        let a = edit(&base, 2, "A");
        let b = edit(&base, 30, "B");
        let l =
            own_line_loss("sa", "shared.txt", &base, &a, &[], &b, &[]).expect("revert not flagged");
        assert_eq!(l.kind, LossKind::OwnLines);
        assert_eq!(l.ranges, vec![(3, 3)]);
        assert_eq!(l.lines, vec!["line 2 A".to_string()]);
        assert!(l.to_string().contains("shared.txt: line 3"), "{l}");
    }

    #[test]
    fn own_line_pure_removal_without_foreign_content_passes() {
        // The spec removes its own debug line: editing its own work.
        let base = "a\nb\n";
        let last = "a\ndebug\nb\n";
        assert!(own_line_loss("s", "f", base, last, &[], base, &[]).is_none());
        // Lines from an earlier own version are not foreign either.
        let earlier = "a\nold\nb\n";
        let back = "a\nold\nb\n";
        assert!(own_line_loss("s", "f", base, last, &[earlier], back, &[]).is_none());
    }

    #[test]
    fn own_line_pure_removal_with_foreign_content_is_a_loss() {
        // Same removal, but the file also holds a line no version of this
        // spec ever sealed: another agent's version was captured.
        let base = "a\nb\n";
        let last = "a\ndebug\nb\n";
        let captured = "a\nb\nTHEIRS\n";
        let l = own_line_loss("s", "f", base, last, &[last], captured, &[]).unwrap();
        assert_eq!(l.lines, vec!["debug".to_string()]);
        assert_eq!(l.ranges, vec![(2, 2)]);
        assert_eq!(l.foreign, vec!["THEIRS".to_string()]);
    }

    #[test]
    fn own_line_removal_beside_lines_another_agent_sealed_passes() {
        // Finding 56: "THEIRS" is foreign to this spec but already sealed by
        // another agent (it is in the last sealed version of the file), so
        // removing the spec's own line next to it is an intentional edit.
        let base = "a\nb\n";
        let last = "a\ndebug\nb\n";
        let sealed_by_other = "a\ndebug\nb\nTHEIRS\n";
        let new = "a\nb\nTHEIRS\n";
        assert!(own_line_loss("s", "f", base, last, &[last, sealed_by_other], new, &[]).is_none());
    }

    #[test]
    fn own_line_edit_with_new_text_is_not_a_loss() {
        let base = numbered(10);
        let a = edit(&base, 2, "A");
        let a2 = edit(&base, 2, "AA");
        assert!(own_line_loss("sa", "f", &base, &a, &[], &a2, &[]).is_none());
    }

    #[test]
    fn own_line_keeping_own_lines_is_not_a_loss() {
        let base = numbered(40);
        let a = edit(&base, 2, "A");
        let both = edit(&a, 30, "B");
        assert!(own_line_loss("sa", "f", &base, &a, &[], &both, &[]).is_none());
        // Removing a base line the spec never added is not this check's concern.
        let removed_base: String = a
            .lines()
            .filter(|l| *l != "line 9")
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(own_line_loss("sa", "f", &base, &a, &[], &removed_base, &[]).is_none());
    }

    #[test]
    fn own_line_emptying_own_file_passes() {
        assert!(own_line_loss("s", "f", "", "x\ny\n", &[], "", &[]).is_none());
    }

    // ── Finding 53: content survives anywhere, duplicates counted ──────

    fn block_file(order: &[&str]) -> String {
        order.iter().map(|l| format!("{l}\n")).collect()
    }

    #[test]
    fn own_moved_block_is_not_a_loss() {
        let base = block_file(&["a", "b", "c", "d", "e", "f"]);
        let last = block_file(&["a", "N1", "N2", "N3", "b", "c", "d", "e", "f"]);
        let moved = block_file(&["a", "b", "c", "d", "e", "N1", "N2", "N3", "f"]);
        assert!(own_line_loss("s", "f", &base, &last, &[], &moved, &[]).is_none());
    }

    #[test]
    fn own_block_moved_to_another_sealed_file_is_not_a_loss() {
        let base = block_file(&["a", "b", "c"]);
        let last = block_file(&["a", "N1", "N2", "b", "c"]);
        let other = block_file(&["x", "N1", "N2"]);
        assert!(own_line_loss("s", "f", &base, &last, &[], &base, &[&other]).is_none());
        // Moved only partly, with foreign content present: the missing line
        // is still a loss.
        let partial = block_file(&["x", "N1"]);
        let captured = block_file(&["a", "b", "c", "THEIRS"]);
        let l = own_line_loss("s", "f", &base, &last, &[], &captured, &[&partial]).unwrap();
        assert_eq!(l.lines, vec!["N2".to_string()]);
    }

    #[test]
    fn own_duplicate_lines_count_each_copy() {
        let base = block_file(&["a", "b"]);
        let last = block_file(&["a", "dup", "b", "dup"]);
        // One copy remains: one of the two added copies is gone.
        let one = block_file(&["THEIRS", "a", "dup", "b"]);
        let l = own_line_loss("s", "f", &base, &last, &[], &one, &[]).unwrap();
        assert_eq!(l.lines, vec!["dup".to_string()]);
        // Both copies remain, one moved.
        let both = block_file(&["dup", "dup", "a", "b"]);
        assert!(own_line_loss("s", "f", &base, &last, &[], &both, &[]).is_none());
    }

    #[test]
    fn merge_moved_block_is_not_a_loss() {
        let base = block_file(&["a", "b", "c", "d", "e"]);
        let side = block_file(&["a", "N1", "N2", "b", "c", "d", "e"]);
        let merged = block_file(&["a", "b", "c", "d", "N1", "N2", "e", "X"]);
        assert!(lost_additions(&base, &side, &merged, &[]).is_empty());
        let s = sides(&[("sa", &side)]);
        assert!(merge_losses("f", &base, &s, &merged, &[]).is_empty());
    }

    #[test]
    fn merge_duplicate_addition_needs_every_copy() {
        let base = block_file(&["a", "b"]);
        let side = block_file(&["a", "dup", "b", "dup"]);
        let merged = block_file(&["a", "dup", "b"]);
        assert_eq!(lost_additions(&base, &side, &merged, &[]), vec![3]);
    }

    fn excused(pairs: &[(&str, &str, &str)]) -> HashMap<String, HashMap<String, usize>> {
        // (side spec, remover's old, remover's new)
        let mut out: HashMap<String, HashMap<String, usize>> = HashMap::new();
        for (spec, old, new) in pairs {
            let e = out.entry(spec.to_string()).or_default();
            for (l, n) in informed_removals(old, new) {
                *e.entry(l.to_string()).or_insert(0) += n;
            }
        }
        out
    }

    #[test]
    fn informed_removal_counts_each_copy() {
        // The remover kept one "None" and removed the other.
        let r = informed_removals("a\nNone\nb\nNone\n", "a\nNone\nb\n");
        assert_eq!(r.get("None"), Some(&1));
        // sa added two "None"; one informed removal excuses one copy only.
        let s = sides(&[("sa", "x\nNone\nNone\n")]);
        let e = excused(&[("sa", "None\nNone\n", "None\n")]);
        let l = merge_losses_informed("f", "x\n", &s, &e, "x\n", &[]);
        assert_eq!(l[0].lines, vec!["None".to_string()]);
    }

    #[test]
    fn informed_rewrite_of_another_specs_line_is_not_a_loss() {
        // sa adds "v1"; sc's seal recorded a base holding "v1" and wrote "v2".
        let s = sides(&[("sa", "v1\n"), ("sc", "v2\n")]);
        let e = excused(&[("sa", "v1\n", "v2\n")]);
        assert!(merge_losses_informed("f", "", &s, &e, "v2\n", &[]).is_empty());
        // sc's own addition is still protected.
        let l = merge_losses_informed("f", "", &s, &e, "v1\n", &[]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].spec, "sc");
    }

    #[test]
    fn concurrent_edits_from_a_shared_base_are_losses() {
        // No seal's recorded base held the other's line: nothing excused.
        let base = "x\n";
        let s = sides(&[("sa", "x\nA\n"), ("sb", "x\nB\n")]);
        let l = merge_losses_informed("f", base, &s, &HashMap::new(), "x\nB\n", &[]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].spec, "sa");
    }

    #[test]
    fn contains_edits_detects_descent() {
        let base = "a\nb\nc\n";
        let x = "a\nX\nb\n"; // adds X, removes c
        assert!(contains_edits(base, x, x));
        assert!(contains_edits(base, x, "a\nX\nb\nY\n"));
        assert!(!contains_edits(base, x, "a\nb\nc\n"));
        assert!(!contains_edits(base, x, "a\nX\nb\nc\n")); // c not removed
    }

    // ── Finding 62 dual invariant: every later deletion survives ───────

    fn with_markers(base: &str) -> String {
        let mut out = String::new();
        for (i, l) in base.lines().enumerate() {
            if i % 4 == 0 && i < 20 {
                out.push_str("#[ignore = \"not landed\"]\n");
            }
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    #[test]
    fn descendant_removal_must_not_come_back() {
        let base = numbered(20);
        let a = with_markers(&base);
        assert_eq!(a.matches("#[ignore").count(), 5);
        let b = base.clone(); // B continued A and removed all five markers
        let descents = vec![("sb".to_string(), a.clone(), b.clone())];
        // sa is superseded by sb, so only sb took part in the merge.
        let s = sides(&[("sb", &b)]);
        // The fixed merge takes the descendant: nothing comes back.
        assert!(resurrections("f", &base, &s, &descents, &b).is_empty());
        // A merge from the original base brings all five back: escalated.
        let FileMergeResult::Clean(old_merge) = three_way_merge(&base, &a, &b) else {
            panic!("expected a clean three-way merge");
        };
        assert_eq!(old_merge.matches("#[ignore").count(), 5);
        let r = resurrections("f", &base, &s, &descents, &old_merge);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].kind, LossKind::Resurrected);
        assert_eq!(r[0].spec, "sb");
        assert_eq!(r[0].lines.len(), 5);
        let esc = r[0].to_escalation("seal-tree merge");
        assert_eq!(esc.conflict_class, MERGE_RESURRECTION_CLASS);
        assert!(
            esc.reason.contains("removed by spec 'sb'"),
            "{}",
            esc.reason
        );
    }

    #[test]
    fn concurrent_spec_keeps_the_markers() {
        // B never saw A's markers: no descent, the merge keeps all five.
        let base = numbered(20);
        let a = with_markers(&base);
        let b = edit(&base, 18, "B");
        let FileMergeResult::Clean(merged) = three_way_merge(&base, &a, &b) else {
            panic!("expected a clean three-way merge");
        };
        assert_eq!(merged.matches("#[ignore").count(), 5);
        let s = sides(&[("sa", &a), ("sb", &b)]);
        assert!(resurrections("f", &base, &s, &[], &merged).is_empty());
        assert!(merge_losses("f", &base, &s, &merged, &[]).is_empty());
    }

    #[test]
    fn same_text_added_by_another_side_is_allowed() {
        let base = "a\n";
        let ancestor = "a\nX\n";
        let descendant = "a\n";
        let other = "a\nX\n"; // a third spec added X on its own
        let s = sides(&[("sb", descendant), ("sc", other)]);
        let d = vec![(
            "sb".to_string(),
            ancestor.to_string(),
            descendant.to_string(),
        )];
        assert!(resurrections("f", base, &s, &d, "a\nX\n").is_empty());
        assert_eq!(resurrections("f", base, &s, &d, "a\nX\nX\n").len(), 1);
    }

    #[test]
    fn anchor_is_the_latest_seal_the_later_version_saw() {
        let base = numbered(12);
        let a1 = edit(&edit(&base, 2, "L1"), 4, "L2"); // seal 1 adds L1, L2
        let a2 = edit(&a1, 8, "L3"); // seal 2 adds L3
        let v = [a1.as_str(), a2.as_str()];
        // Copy taken between the seals, L1's line removed on purpose.
        let b_copy = edit(&base, 4, "L2");
        assert_eq!(anchor_seal(&base, &base, &v, &b_copy), Some(0));
        // Saw both.
        assert_eq!(anchor_seal(&base, &base, &v, &edit(&a2, 10, "B")), Some(1));
        // Saw neither: stale whole-file rewrite.
        assert_eq!(anchor_seal(&base, &base, &v, &edit(&base, 10, "B")), None);
        // Unseen lines of the later seal.
        assert_eq!(additions_missing_from(&a1, &a2, &b_copy), vec![8]);
    }

    #[test]
    fn notice_names_file_lines_agent_and_command() {
        let n = ConvergenceNotice::new("shared.txt", ("sb", "b"), ("sa", "a"), "x\nL3\n", &[1]);
        assert!(
            n.message
                .contains("shared.txt: line(s) 2 added by spec 'sa' (agent a)"),
            "{}",
            n.message
        );
        assert!(
            n.command.contains("--spec sb --paths shared.txt"),
            "{}",
            n.command
        );
    }

    #[test]
    fn blank_or_repeated_lines_are_not_evidence_of_a_copy() {
        let base = "fn a() {\n}\n";
        let a1 = "fn helper() {\n}\n\nfn a() {\n}\n"; // adds helper, "}", ""
        let b = "fn a() {\n}\n\n// b\n"; // has "" and "}" but not the helper
        assert_eq!(anchor_seal(base, base, &[a1], b), None);
        // Restoring base text over another spec's edit is not evidence either.
        let a2 = "NEW\n}\n";
        assert_eq!(anchor_seal(base, a2, &["fn a() {\nX\n}\n"], base), None);
    }

    fn gc_lost(line: usize, text: &str, more: usize) -> LostLine {
        LostLine {
            line,
            text: text.to_string(),
            added_by: "abcdef0123456789".to_string(),
            removed_by: None,
            gc_more: Some(more),
        }
    }

    #[test]
    fn f271_a_line_judged_against_the_anchor_names_the_gc_archived_seal() {
        let s = describe_lost("f.txt", &gc_lost(21, "alpha owns this line", 2));
        assert!(s.contains("f.txt:21 \"alpha owns this line\""), "{s}");
        assert!(
            s.contains("seal abcdef012345 removed by gc, and 2 more"),
            "{s}"
        );
        let s = describe_lost("f.txt", &gc_lost(21, "x", 0));
        assert!(s.contains("removed by gc;"), "no 'and 0 more': {s}");
        let s = describe_lost("f.txt", &gc_lost(0, "", 0));
        assert!(
            s.contains("a sealed line whose text could not be read"),
            "{s}"
        );
    }

    #[test]
    fn f271_merged_judged_lines_count_once() {
        let mut report = AuditReport {
            against: Against::Auto,
            specs: vec![SpecSurvival {
                spec_id: "sa".into(),
                files: vec![FileSurvival {
                    path: "f.txt".into(),
                    seal_id: "s1".into(),
                    status: FileAuditStatus::Checked,
                    checked: 1,
                    skipped: 0,
                    earlier: Default::default(),
                    lost: vec![LostLine {
                        line: 3,
                        text: "kept by the audit".into(),
                        added_by: "s1".into(),
                        removed_by: None,
                        gc_more: None,
                    }],
                    superseded: Vec::new(),
                    captured: Vec::new(),
                    relied: Vec::new(),
                }],
                checked: 1,
                lost: 1,
                superseded: 0,
            }],
            checked: 1,
            lost: 1,
            superseded: 0,
            skipped: 0,
            not_committed: Vec::new(),
            elapsed_ms: 0,
        };
        let judged = |path: &str, lines: Vec<LostLine>| FileSurvival {
            path: path.into(),
            seal_id: "g1".into(),
            status: FileAuditStatus::Checked,
            checked: 2,
            skipped: 0,
            earlier: Default::default(),
            lost: lines,
            superseded: Vec::new(),
            captured: Vec::new(),
            relied: Vec::new(),
        };
        merge_judged(
            &mut report,
            "sa",
            vec![
                judged(
                    "f.txt",
                    vec![
                        gc_lost(3, "kept by the audit", 0),
                        gc_lost(9, "only the anchor saw", 0),
                    ],
                ),
                judged("g.txt", vec![gc_lost(1, "other file", 0)]),
            ],
        );
        assert_eq!(report.lost, 3, "the audit's line once, plus two");
        assert_eq!(report.specs[0].lost, 3);
        assert_eq!(report.specs[0].files.len(), 2);
        merge_judged(
            &mut report,
            "sb",
            vec![judged("h.txt", vec![gc_lost(1, "b", 1)])],
        );
        assert_eq!(report.lost, 4);
        assert_eq!(
            report
                .specs
                .iter()
                .map(|s| s.spec_id.as_str())
                .collect::<Vec<_>>(),
            vec!["sa", "sb"]
        );
    }

    /// Finding 308: the additions memo holds at most its cap, drops the
    /// least recently used answer first, and a hit gives the same answer
    /// as computing it.
    #[test]
    fn f308_additions_memo_is_bounded_and_least_recently_used() {
        let key = |n: u8| AdditionsKey([n; 32], [n; 32]);
        let spans = |n: usize| vec![(0u32, 0u32, 1u32); n];
        let one = AdditionsMemo::entry_bytes(&spans(100));
        let mut m = AdditionsMemo {
            cap: one * 3,
            ..Default::default()
        };
        m.put(key(1), spans(100));
        m.put(key(2), spans(100));
        m.put(key(3), spans(100));
        assert!(m.get(&key(1)).is_some()); // 1 is now the most recent
        m.put(key(4), spans(100)); // evicts 2, the least recently used
        assert!(m.bytes <= m.cap, "{} > {}", m.bytes, m.cap);
        assert!(m.get(&key(2)).is_none());
        for k in [1, 3, 4] {
            assert!(m.get(&key(k)).is_some(), "{k}");
        }
        // An answer larger than the cap is never kept.
        m.put(key(5), spans(1000));
        assert!(m.get(&key(5)).is_none());
        assert!(m.bytes <= m.cap);
        // Asked twice, additions gives the same answer (the second from
        // the memo), on text with repeated lines.
        let base = "a\nb\n\nb\na\n";
        let version = "a\nb\nx\n\nb\nb\na\ny\n";
        let first = additions(base, version);
        assert_eq!(additions(base, version), first);
        assert_eq!(
            first.iter().map(|(_, l)| *l).collect::<Vec<_>>(),
            ["x", "b", "y"]
        );
    }

    /// Finding 308: `additions` on every distinct (old, new) pair a store's
    /// seals recorded equals the reference (the inserted lines of the
    /// untrimmed diff), asked twice so a cached answer is checked too. Run
    /// on a copy of a real store: `WRIT_308_STORE=<checkout> cargo test
    /// -p writ-core --all-features f308_store -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs WRIT_308_STORE, a copy of a real store"]
    fn f308_store_additions_match_the_reference() {
        let Some(root) = std::env::var_os("WRIT_308_STORE") else {
            return;
        };
        let repo = crate::Repository::open(std::path::Path::new(&root)).unwrap();
        let mut pairs: HashSet<(Option<String>, String)> = HashSet::new();
        for entry in std::fs::read_dir(repo.writ_dir().join("seals"))
            .unwrap()
            .flatten()
        {
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Ok(seal) = serde_json::from_slice::<Seal>(&bytes) else {
                continue;
            };
            for c in seal.changes {
                if let Some(n) = c.new_hash {
                    pairs.insert((c.old_hash, n));
                }
            }
        }
        let text = |h: &str| -> Option<String> {
            let b = repo.object_content(h).ok()?;
            (!crate::diff::is_binary(&b)).then(|| String::from_utf8_lossy(&b).into_owned())
        };
        let (mut checked, mut differ, mut moved) = (0usize, 0usize, 0usize);
        for (old, new) in &pairs {
            let Some(n) = text(new) else { continue };
            let o = match old {
                Some(h) => match text(h) {
                    Some(t) => t,
                    None => continue,
                },
                None => String::new(),
            };
            let (ol, nl) = (split_lines(&o), split_lines(&n));
            let want: Vec<(usize, &str)> = crate::diff::diff_ops_reference(&ol, &nl)
                .into_iter()
                .filter_map(|op| match op {
                    crate::diff::EditOp::Insert(j) => Some((j, nl[j])),
                    _ => None,
                })
                .collect();
            let mut want_content: Vec<&str> = want.iter().map(|(_, l)| *l).collect();
            want_content.sort_unstable();
            for _ in 0..2 {
                let got = additions(&o, &n);
                if got != want {
                    moved += 1;
                }
                let mut c: Vec<&str> = got.iter().map(|(_, l)| *l).collect();
                c.sort_unstable();
                if c != want_content || got.len() != want.len() {
                    differ += 1;
                }
            }
            checked += 1;
        }
        eprintln!(
            "f308: {checked} distinct pairs checked; {differ} differ in content, {moved} name a different one of equal lines"
        );
        assert!(checked > 0);
        assert_eq!((differ, moved), (0, 0));
    }
}
