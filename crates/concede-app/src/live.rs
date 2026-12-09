//! Live presence for the checkout (close-the-loop step 4): every open workspace has a
//! file watcher (`concede_core::watch`), and a light tick turns what it saw into the
//! background reads the app already has. Edits from a terminal, an agent or another
//! editor show on the map as they land, without a key press.
//!
//! The tick only drains in-memory channels (no disk, no git): the watcher's own thread
//! does the classifying, the debouncing and the one ignore check per batch.

use std::time::Duration;

use concede_core::{CodeMap, GitCli, MapNode, RepoWatcher};
use gpui::Context;

use crate::ConcedeRoot;
use crate::map_view::MapState;
use crate::workspace::{Workspace, ZoomLevel};

/// How often the tick drains the watchers. Batches arrive at most every 250 ms anyway.
const TICK: Duration = Duration::from_millis(100);

impl ConcedeRoot {
    /// Start the watcher of the workspace on screen, if it has none yet. Starting one walks
    /// the tree on some platforms (inotify), so it happens on the background executor.
    pub(crate) fn start_repo_watch(&mut self, cx: &mut Context<Self>) {
        if self.ws.watcher.is_some() || self.ws.watch_starting {
            return;
        }
        self.ws.watch_starting = true;
        let root = self.ws.root.clone();
        let ws_id = self.ws.id;
        cx.spawn(async move |this, cx| {
            let watcher = cx
                .background_executor()
                .spawn(async move { RepoWatcher::start(GitCli::open(&root)?) })
                .await;
            let _ = this.update(cx, |this, _| {
                let Some(ws) = this.workspace_mut(ws_id) else {
                    return; // closed meanwhile
                };
                ws.watch_starting = false;
                match watcher {
                    Ok(watcher) => ws.watcher = Some(watcher),
                    // Not fatal: the map just doesn't follow edits on its own.
                    Err(error) => eprintln!("concede: can't watch {}: {error}", ws.root.display()),
                }
            });
        })
        .detach();
    }

    /// Drain the watchers every [`TICK`] for as long as the window lives.
    pub(crate) fn start_live_tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let tick = this.update(cx, |this, cx| {
                    this.drain_map_runs(cx);
                    this.apply_watch(cx);
                });
                if tick.is_err() {
                    break; // the window closed
                }
            }
        })
        .detach();
    }

    /// Collect what every workspace's watcher saw, then start the reads the workspace on
    /// screen needs. A parked workspace keeps its stale marks until it's back on screen.
    fn apply_watch(&mut self, cx: &mut Context<Self>) {
        for ws in std::iter::once(&mut self.ws).chain(self.parked.iter_mut()) {
            if let Some(refresh) = ws.watcher.as_ref().and_then(RepoWatcher::drain) {
                ws.stale.merge(refresh);
            }
        }
        if std::mem::take(&mut self.ws.stale.reads) {
            self.ws.reads_due = true;
        }
        if std::mem::take(&mut self.ws.reads_due) {
            self.start_reads_load(cx);
        }
        let stale = self.ws.stale;
        if stale.is_empty() {
            return;
        }
        if matches!(self.ws.map, MapState::Loading) {
            // The read under way sees the new files; it starts the change set read too.
            self.ws.stale.map = false;
            self.ws.stale.changes = false;
        } else if stale.map {
            self.ws.pulse_next = true;
            self.ws.stale.map = false;
            self.ws.stale.changes = false;
            self.start_map_reload(cx);
        } else if stale.changes {
            // A read already running just reads once more after it (`changes_again`).
            self.ws.stale.changes = false;
            self.ws.pulse_next = true;
            self.start_changes_load(cx);
        }
        // An inbox read under way may predate the new record: wait for it, then read again.
        if stale.inbox && !self.ws.inbox_loading {
            self.ws.stale.inbox = false;
            self.start_inbox_load(None, cx);
        }
    }

    /// The workspace with id `id`, on screen or parked.
    pub(crate) fn workspace_mut(&mut self, id: u64) -> Option<&mut Workspace> {
        if self.ws.id == id {
            Some(&mut self.ws)
        } else {
            self.parked.iter_mut().find(|w| w.id == id)
        }
    }
}

/// Where the user is on the map, by name rather than by index, so it survives a re-read
/// that added or removed files: the level, the component and selection, the tree's folds,
/// and the heat until the change set has been read again.
pub(crate) struct MapPlace {
    zoom: ZoomLevel,
    /// Level 3's component and Level 1's selection, by box name.
    component: Option<String>,
    arch_selected: Option<String>,
    /// The Level 3 selection, as node ids from the top down.
    selected: Vec<String>,
    tree_open: Vec<String>,
    tree_cursor: Option<String>,
    heat: Option<crate::map_view::ChangeHeat>,
}

impl MapPlace {
    /// Note where `ws` is, taking its heat along (the old map is about to be replaced).
    pub(crate) fn take(ws: &mut Workspace) -> Self {
        let mut place = Self::of(ws);
        if let MapState::Ready(loaded) = &mut ws.map {
            place.heat = loaded.heat.take();
        }
        place
    }

    /// Note where `ws` is, to open another workspace there (an agent run started from
    /// it). Level 4 comes back as Level 3 on the same node: the other workspace has no
    /// file open.
    pub(crate) fn of(ws: &Workspace) -> Self {
        let arch_name = |i: usize| {
            ws.arch()
                .and_then(|a| a.nodes.get(i))
                .map(|n| n.name.clone())
        };
        let component = ws.component.and_then(arch_name);
        let arch_selected = ws
            .arch_selected
            .and_then(|pos| ws.arch().and_then(|a| a.order.get(pos).copied()))
            .and_then(arch_name);
        let selected = ws
            .structure()
            .map(|map| node_ids(map, &ws.map_selected))
            .unwrap_or_default();
        let (tree_open, tree_cursor) = match &ws.map {
            MapState::Ready(loaded) => ws.tree.place(&loaded.tree),
            _ => (Vec::new(), None),
        };
        Self {
            zoom: ws.zoom,
            component,
            arch_selected,
            selected,
            tree_open,
            tree_cursor,
            heat: None,
        }
    }

    /// Like [`MapPlace::restore`], but onto a workspace just opened: Level 4 becomes
    /// Level 3 (no file is open there).
    pub(crate) fn restore_elsewhere(mut self, ws: &mut Workspace) {
        if self.zoom == ZoomLevel::Code {
            self.zoom = ZoomLevel::Structure;
        }
        ws.zoom = self.zoom;
        self.restore(ws);
    }

    /// Put `ws`, whose map was just read again, back where it was. Whatever is gone falls
    /// back: a vanished component to Level 1, a vanished node to its nearest ancestor.
    pub(crate) fn restore(self, ws: &mut Workspace) {
        let arch_index = |ws: &Workspace, name: &Option<String>| {
            let name = name.as_ref()?;
            ws.arch()?.nodes.iter().position(|n| &n.name == name)
        };
        ws.component = arch_index(ws, &self.component);
        ws.arch_selected = arch_index(ws, &self.arch_selected)
            .and_then(|i| ws.arch().and_then(|a| a.order.iter().position(|&o| o == i)));
        if self.component.is_some() && ws.component.is_none() && ws.zoom == ZoomLevel::Structure {
            ws.zoom = if ws.arch().is_some() {
                ZoomLevel::Architecture
            } else {
                ZoomLevel::Structure
            };
        }
        ws.map_selected = ws
            .structure()
            .map(|map| node_path(map, &self.selected))
            .unwrap_or_default();
        if let MapState::Ready(loaded) = &mut ws.map {
            ws.tree
                .restore(&loaded.tree, &self.tree_open, self.tree_cursor.as_deref());
            if let Some(heat) = self.heat {
                loaded.tree_marks = crate::tree_panel::tree_marks(&loaded.tree, &heat);
                loaded.heat = Some(heat);
            }
        }
    }
}

/// The ids of the nodes along `path` (child indices from the roots).
fn node_ids(map: &CodeMap, path: &[usize]) -> Vec<String> {
    map.ancestry(path).iter().map(|n| n.id.clone()).collect()
}

/// The child indices of the nodes named by `ids`, as far down as they still exist.
fn node_path(map: &CodeMap, ids: &[String]) -> Vec<usize> {
    let mut path = Vec::new();
    let mut level: &[MapNode] = &map.roots;
    for id in ids {
        let Some(i) = level.iter().position(|n| &n.id == id) else {
            break;
        };
        path.push(i);
        level = &level[i].children;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(source: &str) -> CodeMap {
        let path = concede_core::RepoPath::new("A.cs").unwrap();
        CodeMap::from_sources([(path, source)])
    }

    #[test]
    fn a_selection_survives_a_new_type_before_it() {
        let before = map("namespace Shop { class Order { void Submit() {} } }");
        let after = map("namespace Shop { class Basket {} class Order { void Submit() {} } }");
        let order = node_path(&before, &["Shop".to_owned(), "Shop.Order".to_owned()]);
        let ids = node_ids(&before, &[order[0], order[1], 0]);
        assert_eq!(ids, ["Shop", "Shop.Order", "Shop.Order.Submit"]);
        let moved = node_path(&after, &ids);
        assert_eq!(node_ids(&after, &moved), ids);
        assert_ne!(moved, [order[0], order[1], 0], "the index moved with it");
    }

    #[test]
    fn a_vanished_node_falls_back_to_its_ancestor() {
        let after = map("namespace Shop { class Basket {} }");
        let ids = ["Shop".to_owned(), "Shop.Order".to_owned()];
        assert_eq!(node_ids(&after, &node_path(&after, &ids)), ["Shop"]);
        assert!(node_path(&after, &["Gone".to_owned()]).is_empty());
    }
}
