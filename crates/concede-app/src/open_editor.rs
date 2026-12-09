//! `e`: the selected file in your own editor, at its line (close-the-loop step 4). Concede
//! isn't a full editor yet; this is the way out to one. Which editor is core's call
//! (`concede_core::editor`); this module only says which file and line are selected.

use concede_core::RepoPath;
use gpui::Context;

use crate::map_view::MapState;
use crate::workspace::ZoomLevel;
use crate::{ConcedeRoot, View};

impl ConcedeRoot {
    /// The file and line `e` opens: the Changes list's selection when it's open, the tree's
    /// cursor when the tree has the keyboard, else the file at Level 4 (at the change `n`/`p`
    /// went to, or the node zoomed into), else the selected node at Level 3.
    fn editor_target(&self) -> Option<(RepoPath, Option<u32>)> {
        if self.ws.view != View::Map {
            return None;
        }
        let MapState::Ready(loaded) = &self.ws.map else {
            return None;
        };
        if self.ws.changes_open {
            let files = self.visible_files();
            let heat = loaded.heat.as_ref()?;
            let file = &heat.files[*files.get(self.ws.changes_selected)?];
            return Some((file.path.clone(), None));
        }
        if self.ws.tree.focused {
            return Some((self.ws.tree.cursor_file(&loaded.tree)?, None));
        }
        match self.ws.zoom {
            ZoomLevel::Code => {
                let view = self.ws.code_view.as_ref()?;
                let at_change = view
                    .hunk_rows
                    .get(self.ws.code_hunk)
                    .and_then(|&row| view.rows.get(row)?.number);
                let line = at_change.or(view.focus.map(|(start, _)| start));
                Some((RepoPath::new(view.path.clone()).ok()?, line))
            }
            ZoomLevel::Structure => {
                let node = self.ws.structure()?.node(&self.ws.map_selected)?;
                let at = node.locations.first()?;
                Some((at.path.clone(), Some(at.lines.start)))
            }
            _ => None,
        }
    }

    /// Open the selected file in the user's editor, off the UI thread (it looks at PATH and
    /// starts a process).
    pub(crate) fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        let Some((path, line)) = self.editor_target() else {
            return;
        };
        let file = self.ws.root.join(path.as_str());
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = concede_core::open_in_editor(&file, line) {
                    eprintln!(
                        "concede: couldn't open {} in an editor: {error} (set {} to choose one)",
                        file.display(),
                        concede_core::editor::EDITOR_VAR
                    );
                }
            })
            .detach();
    }
}
