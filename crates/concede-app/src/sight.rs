//! What the agent saw, and what it missed, on the map (close-the-loop step 6, ADR 0024).
//!
//! One vocabulary everywhere: blue, quieter than change, for code the agent opened; red
//! for code the change affects that it never opened (a blind spot). The facts come from
//! core (`concede_core::blind_spots`): in a run's workspace from the run's stream, in your
//! checkout from the reads the capture hook recorded for the sessions behind your changes.
//! Reads are a lower bound, so the words are "no recorded read".

use std::collections::HashSet;
use std::path::Path;

use concede_core::blind_spots::{BlindSpot, Seen, blind_spots, modified_ranges};
use concede_core::reads::{ReadRecord, load_reads};
use concede_core::{CodeMap, Concede, MapNode};
use gpui::Context;

use crate::ConcedeRoot;
use crate::arch_view::ArchModel;
use crate::map_view::MapState;

/// Blue: the agent opened it (quieter than change).
pub(crate) const READ_COLOR: u32 = 0x6ea8fe;
/// Red: affected, no recorded read.
pub(crate) const BLIND_COLOR: u32 = 0xe06c75;

/// What one task saw, ready for the view.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sight {
    pub(crate) seen: Seen,
    pub(crate) blind: Vec<BlindSpot>,
    blind_ids: HashSet<String>,
    /// Per Level 1 box: how many blind spots it holds.
    pub(crate) box_blind: Vec<usize>,
    /// Per Level 1 box: the agent opened a file in it without changing it.
    pub(crate) box_read: Vec<bool>,
}

impl Sight {
    /// Work out the blind spots of `seen` on `code`, and count them per Level 1 box.
    pub(crate) fn build(code: &CodeMap, arch: Option<&ArchModel>, seen: Seen) -> Self {
        let blind = blind_spots(code, &seen);
        let blind_ids: HashSet<String> = blind.iter().map(|b| b.id.clone()).collect();
        let (box_blind, box_read) = match arch {
            Some(arch) => arch
                .structures
                .iter()
                .map(|structure| {
                    let blind = structure
                        .nodes()
                        .filter(|n| n.kind.is_type() && blind_ids.contains(&n.id))
                        .count();
                    let read = structure.files.iter().any(|f| {
                        seen.get(f.as_str())
                            .is_some_and(|s| s.opened() && !s.edited)
                    });
                    (blind, read)
                })
                .unzip(),
            None => (Vec::new(), Vec::new()),
        };
        Self {
            seen,
            blind,
            blind_ids,
            box_blind,
            box_read,
        }
    }

    /// The blind spot `node` is, if it is one.
    pub(crate) fn blind_spot(&self, node: &MapNode) -> Option<&BlindSpot> {
        if !self.blind_ids.contains(&node.id) {
            return None;
        }
        self.blind.iter().find(|b| b.id == node.id)
    }

    /// The agent opened `node`'s code without changing its file (changes show as heat).
    pub(crate) fn read_only(&self, node: &MapNode) -> bool {
        let edited = node
            .locations
            .iter()
            .any(|at| self.seen.get(at.path.as_str()).is_some_and(|f| f.edited));
        !edited && self.seen.saw_node(node)
    }

    /// Files opened without being changed.
    pub(crate) fn read_files(&self) -> usize {
        self.seen
            .files
            .values()
            .filter(|f| f.opened() && !f.edited)
            .count()
    }

    /// One line for the bars: `read 7 files · 2 affected, no recorded read`.
    pub(crate) fn summary(&self) -> String {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let read = self.read_files();
        let mut text = format!("read {read} file{}", plural(read));
        match self.blind.len() {
            0 => text.push_str(" · nothing affected went unread"),
            n => text.push_str(&format!(
                " · {n} affected type{} with no recorded read",
                plural(n)
            )),
        }
        text
    }
}

/// The sessions behind `files` (from the decision log's captures) and their reads. Disk
/// work: off the UI thread.
fn read_task_reads(root: &Path, files: &[String]) -> (Vec<String>, Vec<ReadRecord>) {
    let Ok(concede) = Concede::open(root) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(loaded) = concede.load() else {
        return (Vec::new(), Vec::new());
    };
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let sessions = loaded.log.sessions_touching(&files);
    if sessions.is_empty() {
        return (sessions, Vec::new());
    }
    let reads = load_reads(concede.store().dir(), Some(&sessions));
    (sessions, reads)
}

impl ConcedeRoot {
    /// The files the workspace's change set touches.
    fn changed_files(&self) -> Vec<String> {
        self.ws
            .heat()
            .map(|h| h.files.iter().map(|f| f.path.as_str().to_owned()).collect())
            .unwrap_or_default()
    }

    /// In your checkout: read the reads of the sessions behind the changes, then work out
    /// the blind spots. A run's workspace takes its run's stream instead.
    pub(crate) fn start_reads_load(&mut self, cx: &mut Context<Self>) {
        if self.ws.run.is_some() {
            self.update_sight();
            return;
        }
        if self.ws.reads_loading {
            self.ws.reads_again = true;
            return;
        }
        let files = self.changed_files();
        if files.is_empty() {
            self.ws.reads = None;
            self.update_sight();
            return;
        }
        self.ws.reads_loading = true;
        let root = self.ws.root.clone();
        let ws_id = self.ws.id;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { read_task_reads(&root, &files) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(ws) = this.workspace_mut(ws_id) else {
                    return;
                };
                ws.reads_loading = false;
                ws.reads = (!read.0.is_empty()).then_some(read.1);
                let again = std::mem::take(&mut ws.reads_again);
                if this.ws.id == ws_id {
                    this.update_sight();
                    if again {
                        this.start_reads_load(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Work out what the task on screen saw and missed, from what is in memory.
    pub(crate) fn update_sight(&mut self) {
        let started = std::time::Instant::now();
        self.work_out_sight();
        if std::env::var_os("CONCEDE_FRAME_TRACE").is_some() {
            eprintln!("concede: sight worked out in {:.1?}", started.elapsed());
        }
    }

    fn work_out_sight(&mut self) {
        let changed = self.changed_files();
        let seen = if self.ws.run.is_some() {
            let ours = self.team.run().filter(|run| {
                crate::run_view::run_dir(run)
                    .is_some_and(|d| crate::run_view::same_dir(&d, &self.ws.root))
            });
            ours.map(Seen::from_run)
        } else {
            self.ws.reads.as_ref().map(Seen::from_reads)
        };
        let MapState::Ready(loaded) = &self.ws.map else {
            self.ws.sight = None;
            return;
        };
        let diffs = loaded.heat.as_ref().and_then(|h| h.diffs.clone());
        self.ws.sight = seen.map(|mut seen| {
            for file in &changed {
                // Only modified or removed lines affect the code that uses them.
                let ranges = match (&diffs, concede_core::RepoPath::new(file.clone())) {
                    (Some(diffs), Ok(path)) => modified_ranges(diffs.changes(&path)),
                    _ => Vec::new(),
                };
                seen.add_modified(file, ranges);
            }
            Sight::build(&loaded.code, loaded.arch.as_ref(), seen)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use concede_core::reads::ReadKind;
    use concede_core::{LineRange, RepoPath};

    #[test]
    fn read_and_blind_marks_and_the_summary() {
        let files = [
            ("Item.cs", "namespace S { class Item { int Stock; } }"),
            (
                "Service.cs",
                "namespace S { class Service { Item Get() { return null; } } }",
            ),
            (
                "Endpoint.cs",
                "namespace S { class Endpoint { Item Load() { return null; } } }",
            ),
        ];
        let code =
            CodeMap::from_sources(files.iter().map(|(p, s)| (RepoPath::new(*p).unwrap(), *s)));
        let reads = [ReadRecord {
            at: String::new(),
            session: None,
            tool: "Read".to_owned(),
            path: RepoPath::new("Service.cs").unwrap(),
            kind: ReadKind::Opened,
            lines: None,
        }];
        let mut seen = Seen::from_reads(&reads);
        seen.add_modified("Item.cs", vec![LineRange::new(1, 1).unwrap()]);
        let sight = Sight::build(&code, None, seen);
        let node = |id: &str| code.nodes().find(|n| n.id == id).unwrap();
        assert!(sight.read_only(node("S.Service")));
        assert!(!sight.read_only(node("S.Item")), "changed, not just read");
        assert!(sight.blind_spot(node("S.Endpoint")).is_some());
        assert!(sight.blind_spot(node("S.Service")).is_none());
        assert_eq!(
            sight.summary(),
            "read 1 file · 1 affected type with no recorded read"
        );
    }
}
