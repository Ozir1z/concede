//! One open repository's state (ADR 0015, ADR 0019).
//!
//! Everything that belongs to a repository rather than to the window lives here:
//! its decision data, the inbox selection, code mode, the map and their scroll
//! positions. A window shows one `Workspace` today; Phase 7's switcher will hold
//! several and swap which one renders, each keeping its own place.
//!
//! Rust note: this is a child module of `main.rs`, so it can use the parent's
//! private types (`AppData`, `CodeMode`, …) without making them `pub`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use concede_core::CodeMap;
use gpui::{ScrollHandle, UniformListScrollHandle};

use crate::arch_view::ArchModel;
use crate::code_level::CodeView;
use crate::levels::LensStory;
use crate::tree_panel::TreePanel;
use crate::{AppData, CodeMode, FocusArea, View, code_scroll_pool, map_view};

/// Which level of thinking the map shows (ADR 0015). Levels 0, 2 and 4 are templates
/// for now (see `levels.rs`): real layout and data, placeholder depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoomLevel {
    /// Level 0: every open repository as a card (Phase 7 fills this with workspaces).
    Portfolio,
    /// Level 1: components and their dependencies. Home, when the repo has projects.
    Architecture,
    /// Level 2: Level 1 seen through one change story — what it touched, what ripples.
    Story,
    /// Level 3: namespaces, types and members — of one component when zoomed in from
    /// Level 1, or of the whole repo when it has no projects.
    Structure,
    /// Level 4: one member's or type's code.
    Code,
}

pub(crate) struct Workspace {
    /// The repository root, kept so reviews can reopen the log and reload.
    pub(crate) root: PathBuf,
    /// The repository's display name: its directory's name.
    pub(crate) display_name: String,
    pub(crate) data: AppData,
    /// Flat index of the selected decision across all sessions.
    pub(crate) selected: usize,
    /// Which area the keyboard drives.
    pub(crate) focus_area: FocusArea,
    /// Present while editing a file in code mode (ADR 0009).
    pub(crate) code: Option<CodeMode>,
    pub(crate) list_scroll: ScrollHandle,
    pub(crate) detail_scroll: ScrollHandle,
    /// The code-mode editor's vertical scroll (reused across entries, per the
    /// no-recreate-under-same-id gotcha).
    pub(crate) edit_scroll: ScrollHandle,
    /// One per file of the selected decision (for horizontal code scrolling).
    pub(crate) code_scrolls: Vec<ScrollHandle>,
    /// Which top-level view is showing (the map is home).
    pub(crate) view: View,
    /// The Code Map, read on a background task (ADR 0014).
    pub(crate) map: map_view::MapState,
    /// The selected map node, as child indices from the roots.
    pub(crate) map_selected: Vec<usize>,
    pub(crate) map_scroll: ScrollHandle,
    /// Set when the map selection moves by keyboard; the selected node scrolls
    /// itself into view after the next layout and clears it.
    pub(crate) map_reveal: Rc<Cell<bool>>,
    /// The level the map is at.
    pub(crate) zoom: ZoomLevel,
    /// Level 1 selection: a position in `ArchModel::order` (reading order), or none
    /// for the plain overview. Kept while zoomed in, so zooming out lands on the same
    /// component.
    pub(crate) arch_selected: Option<usize>,
    /// The component Level 3 is showing (an index into the component list), if zoomed
    /// in from Level 1.
    pub(crate) component: Option<usize>,
    pub(crate) arch_scroll: ScrollHandle,
    /// Level 2: the story the lens shows (an index into `lens_stories`).
    pub(crate) story_selected: usize,
    /// Example stories, when `CONCEDE_FIXTURES` asks for them and none are recorded.
    pub(crate) example_stories: Vec<LensStory>,
    /// The level Level 3 returns to when stepping out of its top (Level 1 or 2).
    pub(crate) zoomed_from: ZoomLevel,
    /// Level 4: the code being shown (`None` while it reads in the background).
    pub(crate) code_view: Option<CodeView>,
    /// Level 4 without a file: the tree is there to pick one.
    pub(crate) code_empty: bool,
    pub(crate) code_view_scroll: ScrollHandle,
    /// The code list's handle; `code_view_scroll` is its inner handle, for offsets.
    pub(crate) code_list_scroll: UniformListScrollHandle,
    /// The level Level 4 returns to: Level 3 when zoomed in from a node, or wherever the
    /// Changes list was opened.
    pub(crate) code_from: ZoomLevel,
    /// Level 4: the change (index into `CodeView::hunk_rows`) that `n`/`p` last moved to.
    pub(crate) code_hunk: usize,
    /// Bumped per Level 4 read, so a slow read that finishes after another one started
    /// is dropped instead of replacing the newer view.
    pub(crate) code_generation: u64,
    /// The branch's change set, when it arrives before the map is read; projected onto the
    /// map as soon as both are there.
    pub(crate) pending_changes: Option<concede_core::BranchChanges>,
    /// Which layers of the change set the map shows (`u`).
    pub(crate) change_layer: map_view::ChangeLayer,
    /// Levels 1 and 2: hide the projects the task doesn't involve (`t`).
    pub(crate) task_only: bool,
    /// Level 1: draw the dependency lines (`d`).
    pub(crate) arch_lines: bool,
    /// Whether the Changes list overlay is open, and its selection.
    pub(crate) changes_open: bool,
    pub(crate) changes_selected: usize,
    pub(crate) changes_scroll: ScrollHandle,
    /// The solution tree beside the code.
    pub(crate) tree: TreePanel,
    /// The Changes list's handle; `changes_scroll` is its inner handle, for offsets.
    pub(crate) changes_list_scroll: UniformListScrollHandle,
    /// Tells workspaces apart, so a background read that lands after a switch is dropped
    /// instead of applied to the wrong one (ADR 0028).
    pub(crate) id: u64,
    /// A Level 4 read queued by a key or click, started at the next render
    /// (`code_level::start_code_load`).
    pub(crate) pending_code: Option<crate::code_level::CodeRequest>,
    /// A change set read is running.
    pub(crate) changes_loading: bool,
    /// A decision log read (and maybe a review) is running.
    pub(crate) inbox_loading: bool,
    /// Bumped per decision log read; an older read landing late is dropped.
    pub(crate) inbox_generation: u64,
    /// Another change set read was asked for while one ran: start it when that one lands,
    /// since it may have started before the newest edit.
    pub(crate) changes_again: bool,
    /// Bumped per map read, so an older read landing after a newer one started is dropped
    /// (it would reset the selection and lose heat the newer one has already used).
    pub(crate) map_generation: u64,
    /// When the current map read started, so the loading screen can cycle its lines.
    pub(crate) loading_since: std::time::Instant,
    /// Set when this workspace is an agent run's worktree (ADR 0028): read-only, measured
    /// from the run's start.
    pub(crate) run: Option<crate::run_view::RunView>,
    /// A file to open at Level 4 once the map is read.
    pub(crate) open_after_load: Option<concede_core::RepoPath>,
    /// Where to put it once the map is read (a run started from another workspace's node).
    pub(crate) place_after_load: Option<crate::live::MapPlace>,
    /// What the task on screen saw and missed (`sight`), once worked out.
    pub(crate) sight: Option<crate::sight::Sight>,
    /// The story lens carried into Level 3 (zoomed in from Level 2), if it is.
    pub(crate) lens_nodes: Option<crate::levels::LensNodes>,
    /// Files with unsaved changes that aren't on screen, by repo path (ADR 0026). The file
    /// on screen keeps its own in `code_view`.
    pub(crate) unsaved: std::collections::BTreeMap<String, crate::code_level::Unsaved>,
    /// In the checkout: the reads of the sessions behind the changes (`None`: no agent
    /// session touched them).
    pub(crate) reads: Option<Vec<concede_core::reads::ReadRecord>>,
    pub(crate) reads_loading: bool,
    /// Read the reads again after the read under way (they changed meanwhile).
    pub(crate) reads_again: bool,
    /// The reads should be read again (new reads, or a new change set).
    pub(crate) reads_due: bool,
    /// A run workspace's whole change set, kept so focusing an agent can narrow the heat
    /// and widen it again without reading git.
    pub(crate) changes_all: Option<concede_core::BranchChanges>,
    /// When a live run's change set was last asked for again (`run_view::follow_live_run`).
    pub(crate) refreshed_at: Option<std::time::Instant>,
    /// Watches the repository for edits (`live`); `None` until started, or if it can't.
    pub(crate) watcher: Option<concede_core::RepoWatcher>,
    /// A watcher is being started in the background.
    pub(crate) watch_starting: bool,
    /// What the watcher saw that hasn't been read again yet.
    pub(crate) stale: concede_core::Refresh,
    /// The next projected heat came from a read the watcher asked for: pulse what changed.
    pub(crate) pulse_next: bool,
    /// Per component id, the pulse it last got; each pulse's number makes its animation's
    /// element id new, so it plays once from the start.
    pub(crate) pulses: std::collections::BTreeMap<String, u64>,
    pub(crate) pulse_seq: u64,
}

/// Swap the parked workspace `id` with `active`, which is parked in its place. `false`
/// (nothing changed) when no parked workspace has that id.
///
/// Rust note: `std::mem::swap` exchanges the two values in place, so neither workspace is
/// copied or dropped; each keeps its scroll handles and selection.
pub(crate) fn swap_in(active: &mut Workspace, parked: &mut [Workspace], id: u64) -> bool {
    let Some(other) = parked.iter_mut().find(|w| w.id == id) else {
        return false;
    };
    std::mem::swap(active, other);
    true
}

/// Each workspace's id; never reused within a run of the app.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Workspace {
    pub(crate) fn new(root: PathBuf, data: AppData) -> Self {
        let display_name = root
            .canonicalize()
            .unwrap_or_else(|_| root.clone())
            .file_name()
            .map_or_else(
                || "repository".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
        let changes_list_scroll = UniformListScrollHandle::new();
        let changes_scroll = changes_list_scroll.0.borrow().base_handle.clone();
        let code_list_scroll = UniformListScrollHandle::new();
        let code_view_scroll = code_list_scroll.0.borrow().base_handle.clone();
        Self {
            display_name,
            root,
            code_scrolls: code_scroll_pool(&data),
            data,
            selected: 0,
            focus_area: FocusArea::List,
            code: None,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            edit_scroll: ScrollHandle::new(),
            view: View::Map,
            map: map_view::MapState::Loading,
            map_selected: Vec::new(),
            map_scroll: ScrollHandle::new(),
            map_reveal: Rc::new(Cell::new(false)),
            zoom: ZoomLevel::Architecture,
            arch_selected: None,
            component: None,
            arch_scroll: ScrollHandle::new(),
            story_selected: 0,
            example_stories: Vec::new(),
            zoomed_from: ZoomLevel::Architecture,
            code_view: None,
            code_empty: false,
            code_view_scroll,
            code_list_scroll,
            code_from: ZoomLevel::Structure,
            code_hunk: 0,
            code_generation: 0,
            pending_changes: None,
            change_layer: map_view::ChangeLayer::All,
            task_only: false,
            arch_lines: false,
            changes_open: false,
            changes_selected: 0,
            changes_scroll,
            tree: TreePanel::new(),
            changes_list_scroll,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            pending_code: None,
            changes_loading: false,
            inbox_loading: false,
            inbox_generation: 0,
            changes_again: false,
            map_generation: 0,
            loading_since: std::time::Instant::now(),
            run: None,
            open_after_load: None,
            place_after_load: None,
            sight: None,
            lens_nodes: None,
            unsaved: Default::default(),
            reads: None,
            reads_loading: false,
            reads_again: false,
            reads_due: false,
            changes_all: None,
            refreshed_at: None,
            watcher: None,
            watch_starting: false,
            stale: concede_core::Refresh::default(),
            pulse_next: false,
            pulses: std::collections::BTreeMap::new(),
            pulse_seq: 0,
        }
    }

    /// The architecture model, once read (`None` while loading, or for a repo without
    /// project files).
    pub(crate) fn arch(&self) -> Option<&ArchModel> {
        match &self.map {
            map_view::MapState::Ready(loaded) => loaded.arch.as_ref(),
            _ => None,
        }
    }

    /// The branch's change heat, once the map is read.
    pub(crate) fn heat(&self) -> Option<&map_view::ChangeHeat> {
        match &self.map {
            map_view::MapState::Ready(loaded) => loaded.heat.as_ref(),
            _ => None,
        }
    }

    /// The stories the lens can show: the recorded ones, or the examples.
    pub(crate) fn lens_stories(&self) -> Vec<LensStory> {
        if self.data.stories.is_empty() {
            return self.example_stories.clone();
        }
        self.data
            .stories
            .iter()
            .map(|s| LensStory {
                title: s.heading.clone(),
                status: s.status.clone(),
                decisions: s.decisions.len(),
                files: s.files.clone(),
                spans: Some(s.spans.clone()),
                example: false,
            })
            .collect()
    }

    /// The structure Level 3 shows: one component's slice when zoomed in, else the
    /// whole repository.
    /// The whole repository's code map, once read.
    pub(crate) fn code_map(&self) -> Option<&CodeMap> {
        match &self.map {
            map_view::MapState::Ready(loaded) => Some(&loaded.code),
            _ => None,
        }
    }

    pub(crate) fn structure(&self) -> Option<&CodeMap> {
        let map_view::MapState::Ready(loaded) = &self.map else {
            return None;
        };
        match (self.component, &loaded.arch) {
            (Some(i), Some(arch)) => arch.structures.get(i),
            _ => Some(&loaded.code),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(root: &str) -> Workspace {
        Workspace::new(PathBuf::from(root), crate::AppData::default())
    }

    #[test]
    fn switching_swaps_workspaces_and_each_keeps_its_place() {
        let mut active = ws("/checkout");
        active.zoom = ZoomLevel::Structure;
        let run = ws("/checkout/.concede/worktrees/r1");
        let (home_id, run_id) = (active.id, run.id);
        assert_ne!(home_id, run_id, "ids are unique");
        let mut parked = vec![run];

        assert!(!swap_in(&mut active, &mut parked, 999), "unknown id");
        assert_eq!(active.id, home_id);

        assert!(swap_in(&mut active, &mut parked, run_id));
        assert_eq!(active.id, run_id);
        assert_eq!(parked[0].id, home_id);
        assert_eq!(
            parked[0].zoom,
            ZoomLevel::Structure,
            "the checkout kept its level"
        );

        assert!(swap_in(&mut active, &mut parked, home_id));
        assert_eq!(active.root, PathBuf::from("/checkout"));
        assert_eq!(active.zoom, ZoomLevel::Structure);
    }
}
