//! What a task looked at, and what it missed (close-the-loop step 6, ADR 0024).
//!
//! [`Seen`] collects the files a task opened, searched or edited: from a run's stream, or
//! from the reads the capture hook recorded for its sessions. [`blind_spots`] sets that
//! against the code map: the types that use a changed type (one step, like the story lens)
//! and that the task never opened are blind spots. A type counts as changed when existing
//! lines of it were modified or removed ([`modified_ranges`]): code that already exists
//! can't use members that were only added, so pure additions affect nobody. That's a fact from the dependency graph
//! and the read log, not a model's guess. Reads are a lower bound (a shell `cat` leaves no
//! read), so a blind spot means "no recorded read".

use std::collections::{BTreeMap, BTreeSet};

use crate::agent_run::Run;
use crate::code_map::{CodeMap, MapNode};
use crate::model::LineRange;
use crate::reads::{ReadKind, ReadRecord};

/// How a task saw one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSeen {
    /// It changed the file.
    pub edited: bool,
    /// It read all of the file.
    pub whole: bool,
    /// The parts it read, when not all of it.
    pub ranges: Vec<LineRange>,
    /// A search listed it (its name only).
    pub searched: bool,
}

impl FileSeen {
    /// The task saw some of the file's text.
    pub fn opened(&self) -> bool {
        self.edited || self.whole || !self.ranges.is_empty()
    }

    /// The task saw any of `lines` (an edit counts for the whole file).
    pub fn saw(&self, lines: LineRange) -> bool {
        self.edited || self.whole || self.ranges.iter().any(|r| r.overlaps(lines))
    }
}

/// The files a task opened, searched or edited, by repository path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub files: BTreeMap<String, FileSeen>,
    /// Where it modified or removed existing lines, per file (current line numbers).
    pub modified: BTreeMap<String, Vec<LineRange>>,
}

impl Seen {
    /// From a run's stream: every agent's reads and edits.
    pub fn from_run(run: &Run) -> Self {
        let mut seen = Self::default();
        for agent in &run.agents {
            for file in &agent.read {
                seen.entry(file).whole = true;
            }
            for file in &agent.edited {
                seen.entry(file).edited = true;
            }
        }
        seen
    }

    /// From the reads the capture hook recorded.
    pub fn from_reads<'a>(reads: impl IntoIterator<Item = &'a ReadRecord>) -> Self {
        let mut seen = Self::default();
        for read in reads {
            let range = read.range();
            let file = seen.entry(read.path.as_str());
            match (read.kind, range) {
                (ReadKind::Searched, _) => file.searched = true,
                (ReadKind::Opened, None) => file.whole = true,
                (ReadKind::Opened, Some(range)) => file.ranges.push(range),
            }
        }
        seen
    }

    /// Mark `files` as edited (the task's changes).
    pub fn add_edited<'a>(&mut self, files: impl IntoIterator<Item = &'a str>) {
        for file in files {
            self.entry(file).edited = true;
        }
    }

    /// Record where the task modified or removed existing lines of `path` (see
    /// [`modified_ranges`]); the file counts as edited.
    pub fn add_modified(&mut self, path: &str, ranges: Vec<LineRange>) {
        self.entry(path).edited = true;
        if !ranges.is_empty() {
            self.modified
                .entry(path.to_owned())
                .or_default()
                .extend(ranges);
        }
    }

    pub fn get(&self, path: &str) -> Option<&FileSeen> {
        self.files.get(path)
    }

    /// How many files it opened (read or edited).
    pub fn opened_count(&self) -> usize {
        self.files.values().filter(|f| f.opened()).count()
    }

    /// Whether the task saw any of `node`'s declaration.
    pub fn saw_node(&self, node: &MapNode) -> bool {
        node.locations
            .iter()
            .any(|at| self.get(at.path.as_str()).is_some_and(|f| f.saw(at.lines)))
    }

    fn entry(&mut self, path: &str) -> &mut FileSeen {
        self.files.entry(path.to_owned()).or_default()
    }
}

/// A type the change affects that the task never opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlindSpot {
    /// The type's id (`Shop.Api.OrderEndpoint`).
    pub id: String,
    /// Its display name.
    pub name: String,
    /// The changed types it uses, by id.
    pub uses: Vec<String>,
    /// A search listed its file: the task knew the name, not the code.
    pub searched: bool,
}

/// The lines of the current file where `hunks` modified or removed existing lines. Pure
/// insertions are left out; a deletion marks the lines on both sides of where it was.
pub fn modified_ranges(hunks: &[crate::change_store::DiffHunk]) -> Vec<LineRange> {
    hunks
        .iter()
        .map(|d| d.hunk)
        .filter(|h| h.old_lines > 0)
        .filter_map(|h| {
            if h.new_lines > 0 {
                LineRange::new(h.new_start, h.new_start + h.new_lines - 1).ok()
            } else {
                let at = h.new_start.max(1);
                LineRange::new(at, at + 1).ok()
            }
        })
        .collect()
}

/// The types in `map` that use a changed type (one whose declaration overlaps lines the
/// task modified or removed), minus those the task saw (any of their declaration) and
/// those in edited files. Sorted by id.
pub fn blind_spots(map: &CodeMap, seen: &Seen) -> Vec<BlindSpot> {
    let types: BTreeMap<&str, &MapNode> = map
        .nodes()
        .filter(|n| n.kind.is_type())
        .map(|n| (n.id.as_str(), n))
        .collect();
    let edited = |node: &MapNode| {
        node.locations
            .iter()
            .any(|at| seen.get(at.path.as_str()).is_some_and(|f| f.edited))
    };
    let modified = |node: &MapNode| {
        node.locations.iter().any(|at| {
            seen.modified
                .get(at.path.as_str())
                .is_some_and(|ranges| ranges.iter().any(|r| r.overlaps(at.lines)))
        })
    };
    let changed: BTreeSet<&str> = types
        .iter()
        .filter(|(_, n)| modified(n))
        .map(|(id, _)| *id)
        .collect();
    let mut spots: BTreeMap<&str, BlindSpot> = BTreeMap::new();
    for edge in map.edges.iter().filter(|e| changed.contains(e.to.as_str())) {
        let Some(user) = types.get(edge.from.as_str()) else {
            continue;
        };
        if changed.contains(edge.from.as_str()) || edited(user) || seen.saw_node(user) {
            continue;
        }
        let spot = spots
            .entry(edge.from.as_str())
            .or_insert_with(|| BlindSpot {
                id: user.id.clone(),
                name: user.name.clone(),
                uses: Vec::new(),
                searched: user
                    .locations
                    .iter()
                    .any(|at| seen.get(at.path.as_str()).is_some_and(|f| f.searched)),
            });
        if !spot.uses.contains(&edge.to) {
            spot.uses.push(edge.to.clone());
        }
    }
    spots.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RepoPath;

    fn map() -> CodeMap {
        let files = [
            (
                "src/Item.cs",
                "namespace Shop { class Item { int Stock; } }",
            ),
            (
                "src/Service.cs",
                "namespace Shop { class Service { Item Get() { return null; } } }",
            ),
            (
                "src/Endpoint.cs",
                "namespace Shop {\nclass Endpoint {\nItem Load() { return null; }\n}\n}\n",
            ),
            ("src/Other.cs", "namespace Shop { class Other { } }"),
        ];
        CodeMap::from_sources(files.iter().map(|(p, s)| (RepoPath::new(*p).unwrap(), *s)))
    }

    fn read(path: &str, kind: ReadKind, lines: Option<[u32; 2]>) -> ReadRecord {
        ReadRecord {
            at: String::new(),
            session: None,
            tool: "Read".to_owned(),
            path: RepoPath::new(path).unwrap(),
            kind,
            lines,
        }
    }

    #[test]
    fn users_of_a_changed_type_that_were_never_opened_are_blind_spots() {
        let map = map();
        let reads = [
            read("src/Service.cs", ReadKind::Opened, None),
            read("src/Endpoint.cs", ReadKind::Searched, None),
        ];
        let mut seen = Seen::from_reads(&reads);
        seen.add_modified("src/Item.cs", vec![LineRange::new(1, 1).unwrap()]);
        let spots = blind_spots(&map, &seen);
        assert_eq!(spots.len(), 1, "{spots:?}");
        assert_eq!(spots[0].id, "Shop.Endpoint");
        assert_eq!(spots[0].uses, ["Shop.Item"]);
        assert!(spots[0].searched);
        assert_eq!(seen.opened_count(), 2, "Service read, Item edited");
    }

    #[test]
    fn a_partial_read_counts_only_where_it_overlaps() {
        let map = map();
        let mut seen = Seen::from_reads(&[read("src/Endpoint.cs", ReadKind::Opened, Some([1, 1]))]);
        seen.add_modified("src/Item.cs", vec![LineRange::new(1, 1).unwrap()]);
        let ids: Vec<String> = blind_spots(&map, &seen).into_iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            ["Shop.Endpoint", "Shop.Service"],
            "line 1 is before the class"
        );
        let seen = {
            let mut s =
                Seen::from_reads(&[read("src/Endpoint.cs", ReadKind::Opened, Some([2, 3]))]);
            s.add_modified("src/Item.cs", vec![LineRange::new(1, 1).unwrap()]);
            s
        };
        let ids: Vec<String> = blind_spots(&map, &seen).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["Shop.Service"]);
    }

    #[test]
    fn nothing_changed_means_no_blind_spots() {
        assert!(blind_spots(&map(), &Seen::default()).is_empty());
        // Only added lines: existing users can't depend on them.
        let mut seen = Seen::default();
        seen.add_modified("src/Item.cs", Vec::new());
        assert!(blind_spots(&map(), &seen).is_empty());
    }

    #[test]
    fn insertions_are_not_modifications() {
        use crate::change_store::DiffHunk;
        use crate::model::Hunk;
        let hunk = |old_start, old_lines, new_start, new_lines| DiffHunk {
            hunk: Hunk {
                old_start,
                old_lines,
                new_start,
                new_lines,
            },
            removed: Vec::new(),
        };
        let ranges = modified_ranges(&[hunk(3, 0, 4, 2), hunk(10, 2, 12, 1), hunk(20, 1, 20, 0)]);
        assert_eq!(
            ranges,
            [
                LineRange::new(12, 12).unwrap(),
                LineRange::new(20, 21).unwrap()
            ]
        );
    }
}
