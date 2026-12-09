//! The solution tree beside the code at Level 4 (ADR 0025): the map's groups and projects,
//! then folders and files. It follows the open file, marks what changed, and opens any file.
//!
//! The tree itself is core's (`concede_core::FileTree`); this module keeps which nodes are
//! unfolded, where the cursor is, and draws the rows in view.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use concede_core::{FileTree, RepoPath, TreeKind, TreeMark};
use gpui::{
    AnyElement, Context, ScrollHandle, ScrollStrategy, UniformListScrollHandle, div, prelude::*,
    px, rgb, uniform_list,
};

use crate::map_view::{ChangeHeat, ChangeLayer, MapState};
use crate::workspace::ZoomLevel;
use crate::{
    ACCENT, ConcedeRoot, DIVIDER, MUTED, PANEL, ROW_HOVER, ROW_SELECTED, TEXT, vertical_scrollbar,
};

const WIDTH: f32 = 280.0;
const ROW: f32 = 24.0;
const INDENT: f32 = 14.0;
/// Uncommitted work, and the branch's commits (as in the Changes list).
const AMBER: u32 = 0xe5b567;
const QUIET: u32 = 0x7a6a4c;

/// The panel's state, per repository.
pub(crate) struct TreePanel {
    pub(crate) shown: bool,
    /// The keyboard drives the tree instead of the code.
    pub(crate) focused: bool,
    /// Unfolded nodes.
    open: BTreeSet<usize>,
    /// The node the keyboard is on.
    cursor: Option<usize>,
    list_scroll: UniformListScrollHandle,
    /// `list_scroll`'s inner handle, for the scrollbar.
    scroll: ScrollHandle,
}

impl TreePanel {
    pub(crate) fn new() -> Self {
        let list_scroll = UniformListScrollHandle::new();
        let scroll = list_scroll.0.borrow().base_handle.clone();
        Self {
            shown: true,
            focused: false,
            open: BTreeSet::new(),
            cursor: None,
            list_scroll,
            scroll,
        }
    }

    /// A tree was read: node indices from an earlier one mean nothing now.
    pub(crate) fn reset(&mut self, tree: &FileTree) {
        self.open = tree.starts_open();
        self.cursor = None;
    }

    /// The file the cursor is on, if it's on a file.
    pub(crate) fn cursor_file(&self, tree: &FileTree) -> Option<concede_core::RepoPath> {
        match &tree.nodes.get(self.cursor?)?.kind {
            TreeKind::File(path) => Some(path.clone()),
            _ => None,
        }
    }

    /// The folds and the cursor, by node key ([`FileTree::keys`]), to carry over a re-read.
    pub(crate) fn place(&self, tree: &FileTree) -> (Vec<String>, Option<String>) {
        let keys = tree.keys();
        let key = |i: usize| keys.get(i).cloned();
        (
            self.open.iter().filter_map(|&i| key(i)).collect(),
            self.cursor.and_then(key),
        )
    }

    /// Fold and point the panel as [`place`](Self::place) said, on a re-read `tree`; nodes
    /// that are gone are dropped.
    pub(crate) fn restore(&mut self, tree: &FileTree, open: &[String], cursor: Option<&str>) {
        let index: std::collections::HashMap<String, usize> = tree
            .keys()
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect();
        self.open = open.iter().filter_map(|k| index.get(k).copied()).collect();
        self.cursor = cursor.and_then(|k| index.get(k).copied());
    }

    /// Put the cursor on `at`, unfold what is around it and scroll it into view.
    fn reveal(&mut self, tree: &FileTree, at: usize, strategy: ScrollStrategy) {
        self.open.extend(tree.ancestors(at));
        self.cursor = Some(at);
        if let Some(row) = tree.visible(&self.open).iter().position(|&n| n == at) {
            self.list_scroll.scroll_to_item(row, strategy);
        }
    }

    /// Fold or unfold `at`. The cursor never stays inside a folded node.
    fn toggle(&mut self, tree: &FileTree, at: usize) {
        if !self.open.remove(&at) {
            self.open.insert(at);
        } else if self
            .cursor
            .is_some_and(|c| c > at && c < tree.nodes[at].end)
        {
            self.cursor = Some(at);
        }
    }
}

/// The marks of every node for the change set.
pub(crate) fn tree_marks(tree: &FileTree, heat: &ChangeHeat) -> Vec<Option<TreeMark>> {
    let changed: BTreeMap<&RepoPath, TreeMark> = heat
        .files
        .iter()
        .map(|f| {
            let mark = match f.live_lines {
                0 => TreeMark::Branch,
                _ => TreeMark::Uncommitted,
            };
            (&f.path, mark)
        })
        .collect();
    tree.marks(&changed)
}

impl ConcedeRoot {
    fn file_tree(&self) -> Option<&FileTree> {
        match &self.ws.map {
            MapState::Ready(loaded) => Some(&loaded.tree),
            _ => None,
        }
    }

    /// Run `act` on the panel's state with the tree at hand. (The tree sits in `ws.map` and
    /// the state in `ws.tree`: borrowing the two fields separately lets one be changed
    /// while the other is read.)
    fn with_tree<R>(&mut self, act: impl FnOnce(&mut TreePanel, &FileTree) -> R) -> Option<R> {
        match &self.ws.map {
            MapState::Ready(loaded) => Some(act(&mut self.ws.tree, &loaded.tree)),
            _ => None,
        }
    }

    /// The panel in a few words, for the key log.
    pub(crate) fn describe_tree(&self) -> String {
        let panel = &self.ws.tree;
        let at = self
            .file_tree()
            .zip(panel.cursor)
            .map(|(tree, at)| tree.nodes[at].name.clone());
        format!("shown {} focused {} on {at:?}", panel.shown, panel.focused)
    }

    /// Whether the keyboard drives the tree.
    pub(crate) fn in_tree(&self) -> bool {
        self.ws.view == crate::View::Map
            && self.ws.zoom == ZoomLevel::Code
            && self.ws.tree.shown
            && self.ws.tree.focused
    }

    /// `ctrl-b`: show the panel (and go to it), or hide it.
    pub(crate) fn toggle_tree(&mut self) {
        let tree = &mut self.ws.tree;
        tree.shown = !tree.shown;
        tree.focused = tree.shown;
        self.primed = false;
    }

    /// `ctrl-b` above Level 4: go there without a file, in the tree, on the selected project.
    pub(crate) fn open_tree(&mut self) {
        if self.file_tree().is_none() {
            return;
        }
        let project = self.ws.arch().and_then(|arch| {
            let selected = || arch.at(self.ws.arch_selected?);
            let node = &arch.nodes[self.ws.component.or_else(selected)?];
            let id = arch.components.components[node.members[0]].id.clone();
            Some((id, node.group))
        });
        self.ws.code_from = self.ws.zoom;
        self.ws.zoom = ZoomLevel::Code;
        self.ws.put_aside_code_view();
        self.ws.code_empty = true;
        self.ws.tree.shown = true;
        self.ws.tree.focused = true;
        self.with_tree(|panel, tree| {
            let Some((id, group)) = project else { return };
            let Some(mut at) = tree.find_project(&id) else {
                return;
            };
            // The map's "Tests" row stands for the whole group.
            if group {
                at = tree.nodes[at].parent.unwrap_or(at);
            }
            panel.open.insert(at);
            panel.reveal(tree, at, ScrollStrategy::Top);
        });
        self.primed = false;
    }

    /// `tab`: the keyboard moves between the tree and the code.
    pub(crate) fn switch_tree_focus(&mut self) {
        if !self.ws.tree.shown {
            return;
        }
        self.ws.tree.focused = !self.ws.tree.focused;
    }

    /// A file opens: show where it is.
    pub(crate) fn tree_follow(&mut self, path: &RepoPath) {
        self.with_tree(|panel, tree| match tree.find(path) {
            Some(at) => panel.reveal(tree, at, ScrollStrategy::Center),
            None => panel.cursor = None,
        });
        self.primed = false;
    }

    /// Up or down one row.
    pub(crate) fn tree_step(&mut self, delta: isize) {
        self.with_tree(|panel, tree| {
            let rows = tree.visible(&panel.open);
            let at = panel.cursor.and_then(|c| rows.iter().position(|&n| n == c));
            let next = match at {
                Some(at) => at.saturating_add_signed(delta),
                None => 0,
            };
            if let Some(&node) = rows.get(next.min(rows.len().saturating_sub(1))) {
                panel.reveal(tree, node, ScrollStrategy::Nearest);
            }
        });
    }

    /// Left: fold, or go to the parent.
    pub(crate) fn tree_out(&mut self) {
        self.with_tree(|panel, tree| {
            let Some(at) = panel.cursor else { return };
            if panel.open.contains(&at) {
                panel.toggle(tree, at);
            } else if let Some(parent) = tree.nodes[at].parent {
                panel.reveal(tree, parent, ScrollStrategy::Nearest);
            }
        });
    }

    /// Right (not `open`) unfolds, then goes to the first child, and opens a file. Enter
    /// (`open`) folds and unfolds, and opens a file.
    pub(crate) fn tree_in(&mut self, open: bool) {
        let Some((tree, at)) = self.file_tree().zip(self.ws.tree.cursor) else {
            return;
        };
        if let TreeKind::File(path) = &tree.nodes[at].kind {
            let path = path.clone();
            self.open_file(path);
            self.ws.tree.focused = false;
            return;
        }
        self.with_tree(|panel, tree| {
            if !tree.has_children(at) {
                return;
            }
            if open || !panel.open.contains(&at) {
                panel.toggle(tree, at);
            } else {
                panel.reveal(tree, at + 1, ScrollStrategy::Nearest);
            }
        });
    }

    /// A click on a row: open a file, fold or unfold anything else.
    fn tree_click(&mut self, at: usize) {
        self.ws.tree.focused = true;
        let file = self.file_tree().and_then(|t| match &t.nodes.get(at)?.kind {
            TreeKind::File(path) => Some(path.clone()),
            _ => None,
        });
        match file {
            Some(path) => self.open_file(path),
            None => {
                self.with_tree(|panel, tree| {
                    panel.cursor = Some(at);
                    panel.toggle(tree, at);
                });
                self.primed = false;
            }
        }
    }

    /// The panel, or nothing when hidden.
    pub(crate) fn tree_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tree = self.file_tree().filter(|_| self.ws.tree.shown)?;
        let rows = Rc::new(tree.visible(&self.ws.tree.open));
        // Only the rows in view are built.
        let list = uniform_list(
            "file-tree",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let open_file = this.code_path();
                rows.get(range)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|&at| this.tree_row(at, open_file.as_deref(), cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.ws.tree.list_scroll)
        .size_full();
        Some(
            div()
                .relative()
                .flex_none()
                .w(px(WIDTH))
                .min_h_0()
                .py_2()
                .bg(rgb(PANEL))
                .border_r_1()
                .border_color(rgb(DIVIDER))
                .on_scroll(cx.listener(|_this, _ev, _window, cx| cx.notify()))
                .child(list)
                .children(vertical_scrollbar(&self.ws.tree.scroll, cx))
                .into_any_element(),
        )
    }

    fn tree_row(
        &self,
        at: usize,
        open_file: Option<&str>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let MapState::Ready(loaded) = &self.ws.map else {
            return None;
        };
        let node = loaded.tree.nodes.get(at)?;
        let panel = &self.ws.tree;
        let is_open_file = matches!(&node.kind, TreeKind::File(p) if Some(p.as_str()) == open_file);
        let unsaved = matches!(&node.kind, TreeKind::File(p) if self.is_unsaved(p.as_str()));
        let has_cursor = panel.focused && panel.cursor == Some(at);
        let mark =
            loaded.tree_marks.get(at).copied().flatten().filter(|m| {
                *m == TreeMark::Uncommitted || self.ws.change_layer == ChangeLayer::All
            });
        let arrow = match loaded.tree.has_children(at) {
            true if panel.open.contains(&at) => "▾",
            true => "▸",
            false => "",
        };
        let color = match (&node.kind, mark) {
            (TreeKind::File(_), Some(TreeMark::Uncommitted)) => AMBER,
            (TreeKind::Group, _) => MUTED,
            (TreeKind::File(_), None) if !is_open_file => 0xc8c8d0,
            _ => TEXT,
        };
        Some(
            div()
                .id(("tree-row", at))
                .w_full()
                .h(px(ROW))
                .flex()
                .items_center()
                .gap_1()
                .pl(px(8.0 + node.depth as f32 * INDENT))
                .pr(px(14.0))
                .text_size(px(13.0))
                .text_color(rgb(color))
                .border_1()
                .border_color(rgb(if has_cursor {
                    ACCENT
                } else if is_open_file {
                    ROW_SELECTED
                } else {
                    PANEL
                }))
                .cursor_pointer()
                .when(is_open_file, |d| d.bg(rgb(ROW_SELECTED)))
                .when(!is_open_file, |d| {
                    d.hover(|s| s.bg(rgb(ROW_HOVER)).border_color(rgb(ROW_HOVER)))
                })
                .when(matches!(node.kind, TreeKind::Project(_)), |d| {
                    d.font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _window, cx| {
                    this.tree_click(at);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_none()
                        .w(px(14.0))
                        .text_size(px(15.0))
                        .text_color(rgb(MUTED))
                        .child(arrow),
                )
                .child(div().flex_1().min_w_0().truncate().child(node.name.clone()))
                // Unsaved changes: a hollow ring, beside the change mark.
                .when(unsaved, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(TEXT)),
                    )
                })
                .when_some(mark, |d, mark| {
                    d.child(
                        div()
                            .flex_none()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(rgb(match mark {
                                TreeMark::Uncommitted => AMBER,
                                TreeMark::Branch => QUIET,
                            })),
                    )
                })
                .into_any_element(),
        )
    }
}
