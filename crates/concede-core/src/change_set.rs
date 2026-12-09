//! The **change set** projected onto the map (VISION "the change set is the spine",
//! ADR 0021). A [`ChangeSet`] is changed line-spans in the working tree, attributed where
//! we know the story and whether it's reviewed. It projects two ways:
//!
//! - onto [`CodeMap`] nodes by line-span overlap — a member's change also counts for the
//!   type and namespace that contain it, so change heat aggregates up the structure (Levels
//!   3 → 1);
//! - onto [`ComponentMap`] components by file ownership — the architecture level's heat.
//!
//! Both go through the fact seam (ADR 0017): [`ChangeFacts`] is a [`FactProvider`], so the
//! same overlay that draws static heat today is what live presence animates later, and what
//! an extension could contribute.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::change_store::{BranchBase, BranchDiff, DiffHunk};
use crate::code_map::CodeMap;
use crate::components::ComponentMap;
use crate::facts::{Fact, FactProvider};
use crate::model::{CommitId, LineRange, RepoPath};

/// Changed lines in one file, optionally attributed to a story and a review state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSpan {
    pub path: RepoPath,
    /// Lines in the current file (new-side line numbers).
    pub lines: LineRange,
    /// The change story these lines belong to, if known.
    pub story: Option<String>,
    /// Whether the change has been reviewed (approved). Uncommitted/unexplained edits are
    /// unreviewed.
    pub reviewed: bool,
}

/// A set of changed line-spans across the working tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSet {
    pub spans: Vec<ChangeSpan>,
}

/// What a change set is measured against (ADR 0022).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeBase {
    /// The branch's own work: everything since it left the default branch, plus
    /// uncommitted edits.
    Branch(BranchBase),
    /// Uncommitted edits versus HEAD (on the default branch, or when no base was found).
    /// `None` before the first commit.
    Head(Option<CommitId>),
}

impl ChangeBase {
    /// The commit the working tree is diffed against.
    pub fn commit(&self) -> Option<&CommitId> {
        match self {
            ChangeBase::Branch(b) => Some(&b.commit),
            ChangeBase::Head(head) => head.as_ref(),
        }
    }
}

/// A branch's change set in two layers (ADR 0022): everything versus `base`, and the
/// uncommitted part on its own, so the work in progress can stand out from what the branch
/// already committed. On the default branch both layers are the same uncommitted edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchChanges {
    pub base: ChangeBase,
    /// Everything versus `base`: the branch's commits plus uncommitted edits.
    pub changes: ChangeSet,
    /// Uncommitted edits only (versus HEAD). Line numbers are the current file's, like
    /// `changes`, so the layers line up.
    pub uncommitted: ChangeSet,
    /// HEAD, the base of the uncommitted layer (`None` before the first commit).
    pub head: Option<CommitId>,
    /// Both layers' hunks by file, so opening a file needs no git. Shared (`Arc`) because
    /// the view keeps it while background reads use it.
    pub diffs: Arc<BranchDiffs>,
}

impl BranchChanges {
    /// Both layers narrowed to `files`; the diffs stay whole (Level 4 still shows a file's
    /// full diff).
    pub fn only_files(&self, files: &[String]) -> Self {
        Self {
            changes: self.changes.only_files(files),
            uncommitted: self.uncommitted.only_files(files),
            ..self.clone()
        }
    }
}

/// A branch's hunks by file, as of one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchDiffs {
    changes: BTreeMap<RepoPath, Vec<DiffHunk>>,
    uncommitted: BTreeMap<RepoPath, Vec<DiffHunk>>,
    /// Just before the diffs were read: a file modified since may not match them.
    taken: SystemTime,
    /// Changed files' size and modified time when the diffs had been read.
    stamps: BTreeMap<RepoPath, Option<Stamp>>,
}

type Stamp = (u64, SystemTime);

/// File systems stamp with a coarser clock than the system's, so a write just after
/// `taken` can look slightly older than it.
const CLOCK_SLACK: Duration = Duration::from_millis(100);

fn stamp(root: &Path, path: &RepoPath) -> Option<Stamp> {
    let meta = std::fs::metadata(root.join(path.as_str())).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

impl BranchDiffs {
    pub(crate) fn new(root: &Path, diff: BranchDiff, taken: SystemTime) -> Self {
        let mut stamps = BTreeMap::new();
        for (path, _) in diff.changes.iter().chain(&diff.uncommitted) {
            if !stamps.contains_key(path) {
                stamps.insert(path.clone(), stamp(root, path));
            }
        }
        Self {
            changes: diff.changes.into_iter().collect(),
            uncommitted: diff.uncommitted.into_iter().collect(),
            taken,
            stamps,
        }
    }

    /// A file's hunks versus the branch's base; empty when it hasn't changed.
    pub fn changes(&self, path: &RepoPath) -> &[DiffHunk] {
        self.changes.get(path).map_or(&[], Vec::as_slice)
    }

    /// A file's hunks versus HEAD; empty when it has nothing uncommitted.
    pub fn uncommitted(&self, path: &RepoPath) -> &[DiffHunk] {
        self.uncommitted.get(path).map_or(&[], Vec::as_slice)
    }

    /// Whether the file may have changed since these hunks were read: it was modified
    /// after, or (for a changed file) its size or modified time is different. Reads the
    /// file's metadata; keep it off the UI thread.
    pub fn is_stale(&self, root: &Path, path: &RepoPath) -> bool {
        let now = stamp(root, path);
        if now.is_some_and(|(_, modified)| modified + CLOCK_SLACK >= self.taken) {
            return true;
        }
        self.stamps.get(path).is_some_and(|then| *then != now)
    }
}

/// How a change set touches one node (or component): changed lines, and whether any of the
/// change is still unreviewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heat {
    pub changed_lines: u32,
    pub unreviewed: bool,
}

/// First-party fact keys for change heat.
pub const FACT_CHANGED_LINES: &str = "changed_lines";
/// `1.0` when some of a node's change is unreviewed, else `0.0`.
pub const FACT_UNREVIEWED: &str = "unreviewed";

/// Overlap length of two inclusive ranges (0 if they don't overlap).
fn overlap_len(a: LineRange, b: LineRange) -> u32 {
    let start = a.start.max(b.start);
    let end = a.end.min(b.end);
    end.saturating_sub(start)
        .saturating_add(if start <= end { 1 } else { 0 })
}

impl ChangeSet {
    /// A story's change set: the lines its decisions changed, where they are now (from
    /// `Concede::current_lines`), as `(path, lines, reviewed)`. Overlapping or adjacent
    /// lines in a file merge into one span, unreviewed if any part is, so two decisions
    /// editing the same lines count them once.
    pub fn from_story_lines(
        story: Option<&str>,
        lines: impl IntoIterator<Item = (RepoPath, LineRange, bool)>,
    ) -> Self {
        let mut by_path: BTreeMap<RepoPath, Vec<(LineRange, bool)>> = BTreeMap::new();
        for (path, range, reviewed) in lines {
            by_path.entry(path).or_default().push((range, reviewed));
        }
        let mut spans = Vec::new();
        for (path, mut ranges) in by_path {
            ranges.sort_by_key(|(r, _)| (r.start, r.end));
            let mut merged: Vec<(LineRange, bool)> = Vec::new();
            for (range, reviewed) in ranges {
                match merged.last_mut() {
                    Some((last, last_reviewed)) if range.start <= last.end.saturating_add(1) => {
                        if range.end > last.end {
                            *last = LineRange::new(last.start, range.end).unwrap_or(*last);
                        }
                        *last_reviewed &= reviewed;
                    }
                    _ => merged.push((range, reviewed)),
                }
            }
            spans.extend(merged.into_iter().map(|(lines, reviewed)| ChangeSpan {
                path: path.clone(),
                lines,
                story: story.map(str::to_owned),
                reviewed,
            }));
        }
        Self { spans }
    }

    /// Only the spans in `files`: one agent's share of a run (ADR 0028).
    pub fn only_files(&self, files: &[String]) -> Self {
        Self {
            spans: self
                .spans
                .iter()
                .filter(|s| files.iter().any(|f| f == s.path.as_str()))
                .cloned()
                .collect(),
        }
    }

    /// Changed files' hunks as unreviewed, story-less spans.
    pub(crate) fn from_diffs(files: &[(RepoPath, Vec<DiffHunk>)]) -> Self {
        let spans = files
            .iter()
            .flat_map(|(path, hunks)| {
                hunks.iter().map(|h| ChangeSpan {
                    path: path.clone(),
                    lines: h.hunk.new_side(),
                    story: None,
                    reviewed: false,
                })
            })
            .collect();
        Self { spans }
    }

    /// Heat per node id: for each map node, how many of its declared lines a change touches,
    /// and whether any of that change is unreviewed. Nodes with no change are omitted.
    ///
    /// Spans from the working tree (or non-overlapping hunks) don't overlap each other, so
    /// summing per-span overlaps counts each changed line once.
    pub fn node_heat(&self, map: &CodeMap) -> BTreeMap<String, Heat> {
        let mut heat: BTreeMap<String, Heat> = BTreeMap::new();
        if self.spans.is_empty() {
            return heat;
        }
        // Spans by file, so each node looks only at its own files' spans (a big repository
        // has thousands of nodes and hundreds of spans).
        let mut by_path: BTreeMap<&RepoPath, Vec<&ChangeSpan>> = BTreeMap::new();
        for span in &self.spans {
            by_path.entry(&span.path).or_default().push(span);
        }
        for node in map.nodes() {
            let mut lines = 0u32;
            let mut unreviewed = false;
            for loc in &node.locations {
                for span in by_path.get(&loc.path).into_iter().flatten() {
                    let n = overlap_len(loc.lines, span.lines);
                    if n > 0 {
                        lines += n;
                        unreviewed |= !span.reviewed;
                    }
                }
            }
            if lines > 0 {
                heat.insert(
                    node.id.clone(),
                    Heat {
                        changed_lines: lines,
                        unreviewed,
                    },
                );
            }
        }
        heat
    }

    /// Heat per component id, rolled up by file ownership (the architecture level).
    pub fn component_heat(&self, components: &ComponentMap) -> BTreeMap<String, Heat> {
        let mut heat: BTreeMap<String, Heat> = BTreeMap::new();
        for span in &self.spans {
            let Some(owner) = components.owner_of(span.path.as_str()) else {
                continue;
            };
            let len = span.lines.end - span.lines.start + 1;
            let entry = heat.entry(owner.id.clone()).or_insert(Heat {
                changed_lines: 0,
                unreviewed: false,
            });
            entry.changed_lines += len;
            entry.unreviewed |= !span.reviewed;
        }
        heat
    }

    /// The set of files the change set touches, sorted and deduplicated.
    pub fn files(&self) -> Vec<RepoPath> {
        let mut files: Vec<RepoPath> = self.spans.iter().map(|s| s.path.clone()).collect();
        files.sort();
        files.dedup();
        files
    }
}

/// A [`FactProvider`] over a change set, keying heat to node ids (ADR 0017). The view reads
/// `FACT_CHANGED_LINES` / `FACT_UNREVIEWED` the same way it reads structure facts.
#[derive(Debug, Clone)]
pub struct ChangeFacts {
    facts: Vec<Fact>,
}

impl ChangeFacts {
    /// Project a change set onto the map's nodes.
    pub fn project(map: &CodeMap, changes: &ChangeSet) -> Self {
        let mut facts = Vec::new();
        for (node, heat) in changes.node_heat(map) {
            facts.push(Fact::new(
                &node,
                FACT_CHANGED_LINES,
                heat.changed_lines as f64,
            ));
            if heat.unreviewed {
                facts.push(Fact::new(&node, FACT_UNREVIEWED, 1.0));
            }
        }
        Self { facts }
    }
}

impl FactProvider for ChangeFacts {
    fn id(&self) -> &str {
        "changes"
    }
    fn facts(&self) -> Vec<Fact> {
        self.facts.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::Facts;

    fn p(path: &str) -> RepoPath {
        RepoPath::new(path).unwrap()
    }

    fn span(path: &str, start: u32, end: u32, reviewed: bool) -> ChangeSpan {
        ChangeSpan {
            path: p(path),
            lines: LineRange::new(start, end).unwrap(),
            story: None,
            reviewed,
        }
    }

    const SRC: &str = "\
namespace Shop
{
    public class Order
    {
        public int Total() { return 0; }
        public void Cancel() { }
    }
}
";

    #[test]
    fn a_change_set_narrows_to_some_files() {
        let set = ChangeSet {
            spans: vec![
                span("a.py", 1, 2, false),
                span("b.py", 3, 3, false),
                span("a.py", 9, 9, false),
            ],
        };
        let only_a = set.only_files(&["a.py".to_owned()]);
        assert_eq!(only_a.spans.len(), 2);
        assert!(only_a.spans.iter().all(|s| s.path.as_str() == "a.py"));
        assert!(set.only_files(&[]).spans.is_empty());
    }

    #[test]
    fn diffs_go_stale_when_a_file_is_modified_resized_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("A.cs");
        let old = SystemTime::now() - Duration::from_secs(60);
        let write = |text: &str, modified: SystemTime| {
            std::fs::write(&file, text).unwrap();
            let f = std::fs::File::options().write(true).open(&file).unwrap();
            f.set_modified(modified).unwrap();
        };
        write("a\n", old);
        let diff = BranchDiff {
            head: None,
            base: None,
            changes: vec![(p("A.cs"), Vec::new())],
            uncommitted: Vec::new(),
        };
        let diffs = BranchDiffs::new(root, diff, SystemTime::now());
        assert!(!diffs.is_stale(root, &p("A.cs")));
        assert!(!diffs.is_stale(root, &p("never-existed.cs")));
        write("a\n", SystemTime::now());
        assert!(diffs.is_stale(root, &p("A.cs")), "modified since");
        write("a longer one\n", old);
        assert!(diffs.is_stale(root, &p("A.cs")), "other size, old time");
        std::fs::remove_file(&file).unwrap();
        assert!(diffs.is_stale(root, &p("A.cs")), "removed");
    }

    #[test]
    fn heat_aggregates_up_from_member_to_type_to_namespace() {
        let map = CodeMap::from_sources([(p("Order.cs"), SRC)]);
        // Change line 5: the body of Total().
        let changes = ChangeSet {
            spans: vec![span("Order.cs", 5, 5, false)],
        };
        let heat = changes.node_heat(&map);
        // Total (the member) is hit, and so are its containing type and namespace.
        assert!(heat.contains_key("Shop.Order.Total"));
        assert!(heat.contains_key("Shop.Order"));
        assert!(heat.contains_key("Shop"));
        // Cancel, untouched, has no heat.
        assert!(!heat.contains_key("Shop.Order.Cancel"));
        assert!(heat["Shop.Order.Total"].unreviewed);
    }

    #[test]
    fn a_story_counts_its_lines_once_and_only_where_they_are() {
        let map = CodeMap::from_sources([(p("Order.cs"), SRC)]);
        let line =
            |n: u32, reviewed: bool| (p("Order.cs"), LineRange::new(n, n).unwrap(), reviewed);
        // Two decisions edited line 5; a third line 6, reviewed.
        let story = ChangeSet::from_story_lines(
            Some("s1"),
            [line(5, false), line(5, false), line(6, true)],
        );
        assert_eq!(story.spans.len(), 1, "adjacent lines merge");
        assert_eq!(story.spans[0].lines, LineRange::new(5, 6).unwrap());
        assert!(!story.spans[0].reviewed, "unreviewed if any part is");
        assert_eq!(story.spans[0].story.as_deref(), Some("s1"));
        let heat = story.node_heat(&map);
        assert_eq!(heat["Shop.Order"].changed_lines, 2, "line 5 once");
        assert_eq!(heat["Shop.Order.Total"].changed_lines, 1);
        // Apart, they stay apart.
        let apart = ChangeSet::from_story_lines(None, [line(2, true), line(6, true)]);
        assert_eq!(apart.spans.len(), 2);
        assert!(
            ChangeSet::from_story_lines(None, [])
                .node_heat(&map)
                .is_empty()
        );
    }

    #[test]
    fn heat_ignores_spans_in_other_files() {
        let map = CodeMap::from_sources([(p("Order.cs"), SRC), (p("Other.cs"), SRC)]);
        let changes = ChangeSet {
            spans: vec![span("Other.cs", 5, 5, false)],
        };
        let heat = changes.node_heat(&map);
        // Both files declare Shop.Order (a partial type): only Other.cs's part changed.
        assert_eq!(heat["Shop.Order"].changed_lines, 1);
    }

    #[test]
    fn changed_lines_count_the_overlap_only() {
        let map = CodeMap::from_sources([(p("Order.cs"), SRC)]);
        // Two lines changed, both inside the class body.
        let changes = ChangeSet {
            spans: vec![span("Order.cs", 5, 6, true)],
        };
        let heat = changes.node_heat(&map);
        assert_eq!(heat["Shop.Order.Total"].changed_lines, 1); // line 5 only
        assert_eq!(heat["Shop.Order.Cancel"].changed_lines, 1); // line 6 only
        assert_eq!(heat["Shop.Order"].changed_lines, 2); // both, within the type span
        assert!(!heat["Shop.Order"].unreviewed); // the change was reviewed
    }

    #[test]
    fn exposed_through_the_fact_seam() {
        let map = CodeMap::from_sources([(p("Order.cs"), SRC)]);
        let changes = ChangeSet {
            spans: vec![span("Order.cs", 5, 5, false)],
        };
        let provider = ChangeFacts::project(&map, &changes);
        let facts = Facts::from_providers(&[&provider]);
        assert_eq!(
            facts.value("Shop.Order.Total", FACT_CHANGED_LINES),
            Some(1.0)
        );
        assert_eq!(facts.value("Shop.Order.Total", FACT_UNREVIEWED), Some(1.0));
        assert_eq!(facts.value("Shop.Order.Cancel", FACT_CHANGED_LINES), None);
    }

    #[test]
    fn component_heat_rolls_up_by_file_ownership() {
        let map = CodeMap::from_sources([
            (p("src/Core/Order.cs"), SRC),
            (p("src/Web/Page.cs"), "namespace W { class Page { } }"),
        ]);
        let arch = ComponentMap::from_sources(
            [
                (p("src/Core/Core.csproj"), "<Project></Project>"),
                (p("src/Web/Web.csproj"), "<Project></Project>"),
            ],
            &map,
        );
        let changes = ChangeSet {
            spans: vec![
                span("src/Core/Order.cs", 5, 6, false),
                span("src/Web/Page.cs", 1, 1, true),
            ],
        };
        let heat = changes.component_heat(&arch);
        assert_eq!(heat["src/Core/Core.csproj"].changed_lines, 2);
        assert!(heat["src/Core/Core.csproj"].unreviewed);
        assert_eq!(heat["src/Web/Web.csproj"].changed_lines, 1);
        assert!(!heat["src/Web/Web.csproj"].unreviewed);
    }
}
