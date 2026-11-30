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
use gpui::ScrollHandle;

use crate::arch_view::ArchModel;
use crate::{AppData, CodeMode, FocusArea, View, code_scroll_pool, map_view};

/// Which level of thinking the map shows (ADR 0015). Levels 0 (portfolio), 2 (story)
/// and 4 (code) come in later steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoomLevel {
    /// Level 1: components and their dependencies. Home, when the repo has projects.
    Architecture,
    /// Level 3: namespaces, types and members — of one component when zoomed in from
    /// Level 1, or of the whole repo when it has no projects.
    Structure,
}

pub(crate) struct Workspace {
    /// The repository root, kept so reviews can reopen the log and reload.
    pub(crate) root: PathBuf,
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
}

impl Workspace {
    pub(crate) fn new(root: PathBuf, data: AppData) -> Self {
        Self {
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
