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
    /// The newest agent run and its panel (ADR 0027).
    pub(crate) team: crate::team_view::TeamWatch,
}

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
            team: crate::team_view::TeamWatch::default(),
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
                example: false,
            })
            .collect()
    }

    /// The structure Level 3 shows: one component's slice when zoomed in, else the
    /// whole repository.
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
