//! The Level 4 editor (ADR 0026, close-the-loop step 7b): typing into the file on screen.
//!
//! `Enter` or a click starts typing, `Esc` stops. While typing the root reports the
//! `ConcedeEditing` key context, so no map shortcut fires; this module takes the keys that
//! move or delete (arrows, Home/End, Backspace, Enter, Tab), and text arrives through
//! GPUI's input handler ([`EntityInputHandler`]), which is how IME composition and dead keys
//! work. The text lives in the view's [`TextBuffer`]; its rows are drawn from the buffer,
//! only those in view.
//!
//! Geometry is monospace: a caret or selection edge sits at `visual column × cell width`,
//! with tabs expanded to [`TAB`] columns, so hit-testing needs no text shaping. The code
//! list's bounds are recorded each frame by a `canvas` over it ([`EditGeom`]).
//!
//! Written against GPUI's API (Apache-2.0); no code from the Zed editor (GPL).

use std::ops::Range;

use concede_core::text_buffer::{byte_column, expand_tabs, visual_column};
use concede_core::{Pos, Selection, TextBuffer};
use gpui::{
    AnyElement, Bounds, Context, EntityInputHandler, KeyDownEvent, MouseDownEvent, Pixels,
    ScrollStrategy, UTF16Selection, Window, div, point, prelude::*, px, rgb, size,
};

use crate::code_level::{CODE_ROW, RowChange, SaveNote};
use crate::{CODE_HIGHLIGHT, ConcedeRoot, FAINT, TEXT};

/// Columns per tab stop.
pub(crate) const TAB: usize = 4;
/// Where a row's text starts: the line number (52 px) and the change gutter (3 + 12 px).
pub(crate) const TEXT_X: f32 = 67.0;
const CARET: u32 = 0xf0f0f0;
const SELECTION: u32 = 0x33406a;
const ADDED_MARK: u32 = 0xe5b567;
const COMMITTED_MARK: u32 = 0x7a6a4c;
const REMOVED_MARK: u32 = 0xc9625b;

/// An editing command from the keymap (`undo`, `redo`, `cut`, `copy`, `paste_text`,
/// `select_all`, `duplicate_line`, `move_line_up`, `move_line_down`, `toggle_comment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    DuplicateLine,
    MoveLineUp,
    MoveLineDown,
    ToggleComment,
}

/// One file's edit state, wherever it lives (on screen or put aside).
struct FileEdit<'a> {
    buffer: &'a mut TextBuffer,
    stamp: &'a mut Option<concede_core::FileStamp>,
    disk_changed: &'a mut bool,
    saving: &'a mut bool,
    save_note: &'a mut Option<SaveNote>,
}

/// A save to run off the UI thread.
struct SaveJob {
    file: std::path::PathBuf,
    point: u64,
    bytes: Vec<u8>,
    expected: Option<concede_core::FileStamp>,
    force: bool,
}

type SaveResult = (
    u64,
    Result<concede_core::FileStamp, concede_core::SaveError>,
);

impl SaveJob {
    /// Write the file; the history point comes back with the result.
    async fn run(self) -> SaveResult {
        let result = concede_core::save_file(&self.file, &self.bytes, self.expected, self.force);
        (self.point, result)
    }
}

fn point_of(result: &SaveResult) -> u64 {
    result.0
}

/// The code list's geometry from the last frame, for the mouse and the input handler.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EditGeom {
    /// The list's bounds in the window.
    pub(crate) bounds: Bounds<Pixels>,
    /// One character cell's width in the code font.
    pub(crate) cell: f32,
}

/// The buffer position at `x`, `y` (relative to the list's content: scroll applied).
/// Pure, so it's unit-tested.
pub(crate) fn pos_at(buffer: &TextBuffer, x: f32, y: f32, cell: f32) -> Pos {
    let last = buffer.line_count().saturating_sub(1);
    let line = if y <= 0.0 {
        0
    } else {
        ((y / CODE_ROW) as usize).min(last)
    };
    let text = buffer.line(line);
    let column = ((x - TEXT_X) / cell.max(1.0)).round().max(0.0) as usize;
    Pos {
        line,
        col: byte_column(text, column, TAB),
    }
}

/// The x of a position, relative to the list's content.
fn x_of(buffer: &TextBuffer, pos: Pos, cell: f32) -> f32 {
    TEXT_X + visual_column(buffer.line(pos.line), pos.col, TAB) as f32 * cell
}

impl ConcedeRoot {
    /// The file on screen can be typed into: read, and not a run's (read-only) workspace.
    pub(crate) fn can_edit(&self) -> bool {
        !self.viewing_run()
            && self
                .ws
                .code_view
                .as_ref()
                .is_some_and(|v| v.buffer.is_some() && v.problem.is_none())
    }

    pub(crate) fn is_editing(&self) -> bool {
        self.ws.code_view.as_ref().is_some_and(|v| v.editing)
    }

    /// The buffer on screen, if it has unsaved changes.
    pub(crate) fn code_modified(&self) -> bool {
        self.ws
            .code_view
            .as_ref()
            .and_then(|v| v.buffer.as_ref())
            .is_some_and(TextBuffer::is_modified)
    }

    /// The buffer while typing.
    fn edit_buffer(&mut self) -> Option<&mut TextBuffer> {
        self.ws
            .code_view
            .as_mut()
            .filter(|v| v.editing)
            .and_then(|v| v.buffer.as_mut())
    }

    /// The first line in view, whichever view is drawn: the read-only one has ghost rows.
    fn top_line(&self) -> usize {
        let Some(view) = &self.ws.code_view else {
            return 0;
        };
        let top = (-f32::from(self.ws.code_view_scroll.offset().y) / CODE_ROW).max(0.0) as usize;
        if self.is_editing() || self.code_modified() {
            return top;
        }
        view.rows
            .iter()
            .skip(top)
            .find_map(|r| r.number)
            .map_or(0, |n| n as usize - 1)
    }

    /// Start typing (`Enter`, or a click with `at`): the caret goes to `at`, else to the
    /// zoomed-into node when it's in view, else to the first line in view. The editing view
    /// has no ghost rows, so the scroll is moved to keep the same first line.
    pub(crate) fn start_editing(&mut self, at: Option<Pos>) -> bool {
        if !self.can_edit() {
            return false;
        }
        let top = self.top_line();
        let rows_in_view = (f32::from(self.edit_geom.get().bounds.size.height) / CODE_ROW) as usize;
        let was_plain = !self.is_editing() && !self.code_modified();
        let Some(view) = self.ws.code_view.as_mut() else {
            return false;
        };
        let Some(buffer) = view.buffer.as_mut() else {
            return false;
        };
        let focus = view
            .focus
            .map(|(start, _)| start as usize - 1)
            .filter(|&l| l >= top && l < top + rows_in_view.max(1));
        let caret = at.unwrap_or_else(|| Pos {
            line: focus.unwrap_or(top),
            col: 0,
        });
        if at.is_some() || was_plain {
            buffer.move_to(buffer.clip(caret), false);
        }
        view.editing = true;
        if was_plain {
            let x = self.ws.code_view_scroll.offset().x;
            self.ws
                .code_view_scroll
                .set_offset(point(x, px(-(top as f32) * CODE_ROW)));
        }
        self.primed = false;
        true
    }

    /// Stop typing (`Esc`). Unsaved changes stay, and so does the editing view showing them.
    pub(crate) fn stop_editing(&mut self) {
        self.close_find();
        let modified = self.code_modified();
        let top = self.top_line();
        let Some(view) = self.ws.code_view.as_mut() else {
            return;
        };
        view.editing = false;
        view.marked = None;
        if !modified {
            // Back to the read-only rows: keep the same first line in view.
            let row = view
                .rows
                .iter()
                .position(|r| r.number.is_some_and(|n| n as usize > top))
                .unwrap_or(0);
            let x = self.ws.code_view_scroll.offset().x;
            self.ws
                .code_view_scroll
                .set_offset(point(x, px(-(row as f32) * CODE_ROW)));
        }
        self.primed = false;
    }

    /// A key while typing: moves, deletes, new lines, tabs and `Esc`. `false` for keys left
    /// to the input handler (text) or to nobody.
    pub(crate) fn editor_key(&mut self, ev: &KeyDownEvent) -> bool {
        if self.is_finding() {
            return self.find_key(ev);
        }
        let stroke = &ev.keystroke;
        let m = stroke.modifiers;
        if stroke.key == "escape" {
            self.stop_editing();
            return true;
        }
        let page = ((f32::from(self.edit_geom.get().bounds.size.height) / CODE_ROW) as usize)
            .saturating_sub(1)
            .max(1);
        // Ctrl on Windows and Linux, Alt (option) on macOS moves by word.
        let word = m.control || m.alt;
        let shift = m.shift;
        let Some(buffer) = self.edit_buffer() else {
            return false;
        };
        match stroke.key.as_str() {
            "left" if word => buffer.move_word_left(shift),
            "left" => buffer.move_left(shift),
            "right" if word => buffer.move_word_right(shift),
            "right" => buffer.move_right(shift),
            // Alt-up/down move lines (a key binding).
            "up" if !m.alt => buffer.move_up(1, shift),
            "down" if !m.alt => buffer.move_down(1, shift),
            "pageup" => buffer.move_up(page, shift),
            "pagedown" => buffer.move_down(page, shift),
            "home" if m.control || m.platform => buffer.move_doc_start(shift),
            "home" => buffer.move_line_start(shift),
            "end" if m.control || m.platform => buffer.move_doc_end(shift),
            "end" => buffer.move_line_end(shift),
            "backspace" if word => buffer.delete_word_back(),
            "backspace" => buffer.backspace(),
            "delete" if word => buffer.delete_word_forward(),
            "delete" => buffer.delete(),
            "enter" if !m.control && !m.platform => buffer.newline(),
            "tab" if shift && !m.control => buffer.outdent_lines(),
            "tab" if !m.control => {
                let (start, end) = buffer.selection().range();
                if start.line == end.line {
                    buffer.insert_tab();
                } else {
                    buffer.indent_lines();
                }
            }
            _ => return false,
        }
        self.caret_follow();
        true
    }

    /// Run an editing command. Cut and copy with nothing selected take the caret's line.
    pub(crate) fn edit_command(&mut self, command: Command, cx: &mut Context<Self>) {
        let paste = match command {
            Command::Paste => cx.read_from_clipboard().and_then(|c| c.text()),
            _ => None,
        };
        let comment = self.ws.code_view.as_ref().and_then(|v| {
            concede_core::text_buffer::line_comment_for(std::path::Path::new(&v.path))
        });
        if self.is_finding() {
            // Only pasting means something in the find bar.
            if let Some(text) = paste {
                self.find_insert(&text);
                cx.notify();
            }
            return;
        }
        let Some(buffer) = self.edit_buffer() else {
            return;
        };
        match command {
            Command::Undo => {
                buffer.undo();
            }
            Command::Redo => {
                buffer.redo();
            }
            Command::Cut | Command::Copy => {
                let before = buffer.selection();
                if before.is_empty() {
                    buffer.select_line_at(before.head.line);
                }
                let text = buffer.selected_text();
                if command == Command::Cut {
                    buffer.insert("");
                } else {
                    buffer.set_selection(before);
                }
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
            Command::Paste => match paste {
                Some(text) => buffer.insert(&text),
                None => return,
            },
            Command::SelectAll => buffer.select_all(),
            Command::DuplicateLine => buffer.duplicate_lines(),
            Command::MoveLineUp => buffer.move_lines(true),
            Command::MoveLineDown => buffer.move_lines(false),
            Command::ToggleComment => match comment {
                Some(prefix) => buffer.toggle_comment(prefix),
                None => return,
            },
        }
        self.caret_follow();
        cx.notify();
    }

    /// `ctrl-s`: write the file, in the background (`concede_core::save_file`: a temporary
    /// file renamed over the original). Refused when the file changed on disk since it was
    /// read; after that refusal, `ctrl-s` again overwrites. Nothing is written when there
    /// are no changes, so the file stays byte-identical.
    pub(crate) fn save_edits(&mut self, cx: &mut Context<Self>) {
        if self.viewing_run() {
            return;
        }
        let Some(path) = self.ws.code_view.as_ref().map(|v| v.path.clone()) else {
            return;
        };
        let ws_id = self.ws.id;
        let Some(job) = self.start_save(ws_id, &path, true) else {
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(job.run()).await;
            let _ = this.update(cx, |this, cx| {
                this.finish_save(ws_id, &path, point_of(&result), result.1);
                cx.notify();
            });
        })
        .detach();
    }

    /// Get `path` in workspace `ws_id` ready to write: its bytes and history point, and the
    /// check to make. `None` when there's nothing to save or a save is already running.
    /// `again` lets a save right after a refusal overwrite.
    fn start_save(&mut self, ws_id: u64, path: &str, again: bool) -> Option<SaveJob> {
        let file = self.workspace(ws_id)?.root.join(path);
        let edit = self.file_edit(ws_id, path)?;
        if !edit.buffer.is_modified() || *edit.saving {
            return None;
        }
        // Overwrite a file changed on disk only on the ctrl-s right after the refusal said
        // so; the footer's "changed on disk" alone doesn't count as seen.
        let force = again && *edit.save_note == Some(SaveNote::Refused);
        *edit.saving = true;
        *edit.save_note = Some(SaveNote::Saving);
        Some(SaveJob {
            file,
            point: edit.buffer.save_point(),
            bytes: edit.buffer.to_bytes(),
            expected: *edit.stamp,
            force,
        })
    }

    /// A save came back: mark the buffer saved at the point that was written, or say why
    /// not. The file may have left the screen meanwhile.
    fn finish_save(
        &mut self,
        ws_id: u64,
        path: &str,
        point: u64,
        result: Result<concede_core::FileStamp, concede_core::SaveError>,
    ) {
        let Some(edit) = self.file_edit(ws_id, path) else {
            return;
        };
        *edit.saving = false;
        *edit.save_note = Some(match result {
            Ok(stamp) => {
                edit.buffer.mark_saved_at(point);
                *edit.stamp = Some(stamp);
                *edit.disk_changed = false;
                SaveNote::Saved(chrono::Local::now().format("%H:%M:%S").to_string())
            }
            Err(concede_core::SaveError::Changed) => {
                *edit.disk_changed = true;
                SaveNote::Refused
            }
            Err(error) => SaveNote::Failed(error.to_string()),
        });
        // Saved and off screen: nothing left to keep aside.
        if let Some(ws) = self.workspace_mut(ws_id) {
            let saved = ws
                .unsaved
                .get(path)
                .is_some_and(|u| !u.buffer.is_modified() && !u.saving);
            if saved {
                ws.unsaved.remove(path);
            }
        }
    }

    fn workspace(&self, ws_id: u64) -> Option<&crate::workspace::Workspace> {
        if self.ws.id == ws_id {
            return Some(&self.ws);
        }
        self.parked.iter().find(|w| w.id == ws_id)
    }

    /// The edit state of `path` in workspace `ws_id`: on screen, or put aside.
    fn file_edit(&mut self, ws_id: u64, path: &str) -> Option<FileEdit<'_>> {
        let ws = self.workspace_mut(ws_id)?;
        if let Some(v) = ws.code_view.as_mut().filter(|v| v.path == path) {
            return Some(FileEdit {
                buffer: v.buffer.as_mut()?,
                stamp: &mut v.stamp,
                disk_changed: &mut v.disk_changed,
                saving: &mut v.saving,
                save_note: &mut v.save_note,
            });
        }
        let u = ws.unsaved.get_mut(path)?;
        Some(FileEdit {
            buffer: &mut u.buffer,
            stamp: &mut u.stamp,
            disk_changed: &mut u.disk_changed,
            saving: &mut u.saving,
            save_note: &mut u.save_note,
        })
    }

    /// Whether `path` has unsaved changes in the workspace on screen.
    pub(crate) fn is_unsaved(&self, path: &str) -> bool {
        self.ws.unsaved.contains_key(path)
            || (self.code_modified() && self.ws.code_view.as_ref().is_some_and(|v| v.path == path))
    }

    /// Files with unsaved changes in the workspace on screen.
    pub(crate) fn unsaved_count(&self) -> usize {
        self.ws.unsaved.len() + usize::from(self.code_modified())
    }

    /// Every file with unsaved changes, in every open workspace: (workspace, path).
    fn all_unsaved(&self) -> Vec<(u64, String)> {
        std::iter::once(&self.ws)
            .chain(&self.parked)
            .flat_map(|ws| {
                let on_screen = ws
                    .code_view
                    .as_ref()
                    .filter(|v| v.buffer.as_ref().is_some_and(TextBuffer::is_modified))
                    .map(|v| v.path.clone());
                on_screen
                    .into_iter()
                    .chain(ws.unsaved.keys().cloned())
                    .map(move |path| (ws.id, path))
            })
            .collect()
    }

    /// The window wants to close: fine without unsaved changes, else ask (save all,
    /// discard, cancel) and close later if the answer says so.
    pub(crate) fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let files = self.all_unsaved();
        if files.is_empty() || self.close_anyway {
            return true;
        }
        let message = match files.len() {
            1 => "1 file has unsaved changes".to_owned(),
            n => format!("{n} files have unsaved changes"),
        };
        let names: Vec<&str> = files.iter().map(|(_, p)| p.as_str()).collect();
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &message,
            Some(&names.join("\n")),
            &["Save all", "Discard", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.ok();
            let _ = this.update_in(cx, |this, window, cx| match choice {
                Some(0) => this.save_all_and_close(window, cx),
                Some(1) => {
                    this.close_anyway = true;
                    window.remove_window();
                }
                _ => {}
            });
        })
        .detach();
        false
    }

    /// Save every unsaved file, then close if all of them were written. A refused or
    /// failed save keeps the window open, with the reason in that file's footer.
    fn save_all_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let jobs: Vec<(u64, String, SaveJob)> = self
            .all_unsaved()
            .into_iter()
            .filter_map(|(ws_id, path)| {
                let job = self.start_save(ws_id, &path, false)?;
                Some((ws_id, path, job))
            })
            .collect();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    let mut results = Vec::new();
                    for (ws_id, path, job) in jobs {
                        results.push((ws_id, path, job.run().await));
                    }
                    results
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut all_saved = true;
                for (ws_id, path, result) in results {
                    all_saved &= result.1.is_ok();
                    this.finish_save(ws_id, &path, point_of(&result), result.1);
                }
                if all_saved && this.all_unsaved().is_empty() {
                    this.close_anyway = true;
                    window.remove_window();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Type `text` at the caret, replacing the selection (the input handler's path, and the
    /// snapshot's `type:` key).
    pub(crate) fn edit_insert(&mut self, text: &str) {
        if self.is_finding() {
            self.find_insert(text);
            return;
        }
        if let Some(view) = self.ws.code_view.as_mut() {
            view.marked = None;
        }
        if let Some(buffer) = self.edit_buffer() {
            buffer.insert(text);
            self.caret_follow();
        }
    }

    /// Keep the caret in view: vertically by line, horizontally by a few cells' margin.
    pub(crate) fn caret_follow(&mut self) {
        let geom = self.edit_geom.get();
        let Some(buffer) = self.ws.code_view.as_ref().and_then(|v| v.buffer.as_ref()) else {
            return;
        };
        let caret = buffer.caret();
        let x = x_of(buffer, caret, geom.cell);
        self.ws
            .code_list_scroll
            .scroll_to_item(caret.line, ScrollStrategy::Nearest);
        let offset = self.ws.code_view_scroll.offset();
        let width = f32::from(geom.bounds.size.width);
        let shown = -f32::from(offset.x);
        let margin = 4.0 * geom.cell;
        let new_x = if width <= 0.0 {
            shown
        } else if x - shown > width - margin {
            x - width + margin
        } else if x - shown < TEXT_X + margin {
            (x - TEXT_X - margin).max(0.0)
        } else {
            shown
        };
        if new_x != shown {
            self.ws
                .code_view_scroll
                .set_offset(point(px(-new_x), offset.y));
        }
    }

    /// Where a window point falls in the buffer (the editing view's rows).
    fn edit_pos_at(&self, at: gpui::Point<Pixels>) -> Option<Pos> {
        let geom = self.edit_geom.get();
        let offset = self.ws.code_view_scroll.offset();
        let buffer = self.ws.code_view.as_ref()?.buffer.as_ref()?;
        let x = f32::from(at.x - geom.bounds.origin.x - offset.x);
        let y = f32::from(at.y - geom.bounds.origin.y - offset.y);
        Some(pos_at(buffer, x, y, geom.cell))
    }

    /// Where a window point falls in the read-only view, which has ghost rows.
    fn plain_pos_at(&self, at: gpui::Point<Pixels>) -> Option<Pos> {
        let geom = self.edit_geom.get();
        let offset = self.ws.code_view_scroll.offset();
        let view = self.ws.code_view.as_ref()?;
        let buffer = view.buffer.as_ref()?;
        let y = f32::from(at.y - geom.bounds.origin.y - offset.y).max(0.0);
        let row = (y / CODE_ROW) as usize;
        let line = view
            .rows
            .iter()
            .skip(row)
            .find_map(|r| r.number)
            .map_or(buffer.line_count().saturating_sub(1), |n| n as usize - 1);
        let x = f32::from(at.x - geom.bounds.origin.x - offset.x);
        let column = ((x - TEXT_X) / geom.cell.max(1.0)).round().max(0.0) as usize;
        Some(Pos {
            line,
            col: byte_column(buffer.line(line), column, TAB),
        })
    }

    /// A click in the code: place the caret (start typing first), a double click selects
    /// a word, a triple click the line, shift-click extends the selection.
    pub(crate) fn edit_mouse_down(&mut self, ev: &MouseDownEvent) -> bool {
        if !self.can_edit() {
            return false;
        }
        if !self.is_editing() {
            let editing_rows = self.code_modified();
            let at = if editing_rows {
                self.edit_pos_at(ev.position)
            } else {
                self.plain_pos_at(ev.position)
            };
            self.start_editing(at);
            self.edit_dragging = true;
            return true;
        }
        let Some(pos) = self.edit_pos_at(ev.position) else {
            return false;
        };
        let Some(buffer) = self.edit_buffer() else {
            return false;
        };
        match ev.click_count {
            2 => buffer.select_word_at(pos),
            3 => buffer.select_line_at(pos.line),
            _ => buffer.move_to(pos, ev.modifiers.shift),
        }
        self.edit_dragging = ev.click_count < 2;
        true
    }

    /// The mouse moved with the button held: extend the selection.
    pub(crate) fn edit_mouse_drag(&mut self, at: gpui::Point<Pixels>) -> bool {
        if !self.edit_dragging || !self.is_editing() {
            return false;
        }
        let Some(pos) = self.edit_pos_at(at) else {
            return false;
        };
        let Some(buffer) = self.edit_buffer() else {
            return false;
        };
        buffer.move_to(pos, true);
        self.caret_follow();
        true
    }

    /// The rows in `range` of the editing view: line number, change gutter (while the
    /// buffer is unmodified: live marks are step 7c), selection, text and caret.
    pub(crate) fn edit_rows(&self, range: Range<usize>) -> Vec<AnyElement> {
        let Some(view) = &self.ws.code_view else {
            return Vec::new();
        };
        let Some(buffer) = &view.buffer else {
            return Vec::new();
        };
        let cell = self.edit_geom.get().cell;
        let (start, end) = buffer.selection().range();
        let caret = view.editing.then(|| buffer.caret());
        range
            .filter(|&i| i < buffer.line_count())
            .map(|i| {
                let line = buffer.line(i);
                // While finding, the selection is the current match: drawn as that.
                let selecting = start != end && view.find.is_none();
                let selected = (selecting && start.line <= i && i <= end.line).then(|| {
                    let from = if i == start.line {
                        visual_column(line, start.col, TAB)
                    } else {
                        0
                    };
                    let to = if i == end.line {
                        visual_column(line, end.col, TAB)
                    } else {
                        // The line break counts as one cell.
                        visual_column(line, line.len(), TAB) + 1
                    };
                    (from, to)
                });
                let removed = view.removed_above.get(i).copied().unwrap_or(false);
                let mark = match view.line_marks.get(i) {
                    Some(RowChange::Added { live: true }) => Some(ADDED_MARK),
                    Some(RowChange::Added { live: false }) => Some(COMMITTED_MARK),
                    _ => None,
                };
                let focus = view
                    .focus
                    .is_some_and(|(a, b)| (a as usize..=b as usize).contains(&(i + 1)));
                // Find matches on this line: (from, to, current) in visual columns.
                let found: Vec<(usize, usize, bool)> = view.find.as_ref().map_or(Vec::new(), |f| {
                    let current = f.current.and_then(|c| f.matches.get(c)).map(|m| m.0);
                    f.on_line(i)
                        .iter()
                        .map(|(s, e)| {
                            let to = if e.line == i { e.col } else { line.len() };
                            (
                                visual_column(line, s.col, TAB),
                                visual_column(line, to, TAB),
                                Some(*s) == current,
                            )
                        })
                        .collect()
                });
                let spans = view.colors.as_ref().and_then(|c| c.spans(i, Some(line)));
                let tabs = line.contains('\t').then_some(line);
                let text = expand_tabs(line, TAB);
                div()
                    .flex()
                    .w_full()
                    .h(px(CODE_ROW))
                    .when(focus, |d| d.bg(rgb(CODE_HIGHLIGHT)))
                    .child(
                        div()
                            .w(px(52.0))
                            .flex_none()
                            .pr_2()
                            .text_right()
                            .text_color(rgb(FAINT))
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .relative()
                            .w(px(3.0))
                            .flex_none()
                            .mr_3()
                            .when_some(mark, |d, mark| d.bg(rgb(mark)))
                            // Lines removed just above: a short red tick across the gutter.
                            .when(removed, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-1.0))
                                        .left(px(-4.0))
                                        .w(px(10.0))
                                        .h(px(2.0))
                                        .bg(rgb(REMOVED_MARK)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .pr_4()
                            .whitespace_nowrap()
                            .text_color(rgb(TEXT))
                            .children(found.into_iter().map(|(from, to, current)| {
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(px(from as f32 * cell))
                                    .w(px((to.saturating_sub(from)) as f32 * cell))
                                    .bg(rgb(if current {
                                        crate::find::CURRENT_BG
                                    } else {
                                        crate::find::MATCH_BG
                                    }))
                            }))
                            .children(selected.map(|(from, to)| {
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(px(from as f32 * cell))
                                    .w(px((to.saturating_sub(from)) as f32 * cell))
                                    .bg(rgb(SELECTION))
                            }))
                            .child(crate::colors::styled(
                                if text.is_empty() {
                                    " ".to_owned()
                                } else {
                                    text
                                },
                                spans,
                                tabs,
                            ))
                            .children(caret.filter(|c| c.line == i).map(|c| {
                                let x = visual_column(line, c.col, TAB) as f32 * cell;
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(px(x - 1.0))
                                    .w(px(2.0))
                                    .bg(rgb(CARET))
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The longest line, which sets the editing view's scrollable width.
    pub(crate) fn edit_longest(&self) -> usize {
        let Some(buffer) = self.ws.code_view.as_ref().and_then(|v| v.buffer.as_ref()) else {
            return 0;
        };
        (0..buffer.line_count())
            .max_by_key(|&i| buffer.line(i).len())
            .unwrap_or(0)
    }

    /// After an edit, work the change marks out again in the background (a line diff of the
    /// buffer against the file at the base and HEAD). One update at a time; one that comes
    /// back to an older buffer is followed by the next at the following frame.
    pub(crate) fn update_live_marks(&mut self, cx: &mut Context<Self>) {
        let ws_id = self.ws.id;
        let Some(view) = self.ws.code_view.as_mut() else {
            return;
        };
        let (Some(buffer), Some(old)) = (&view.buffer, &view.old_texts) else {
            return;
        };
        if view.marks_job || buffer.revision() == view.marks_revision {
            return;
        }
        let revision = buffer.revision();
        let lines: Vec<String> = buffer.lines().map(str::to_owned).collect();
        let old = old.clone();
        let for_texts = old.clone();
        view.marks_job = true;
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let marks = cx
                .background_executor()
                .spawn(async move {
                    concede_core::line_diff::live_marks(&lines, &old.base, old.head.as_deref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.ws.id != ws_id {
                    return;
                }
                let Some(view) = this.ws.code_view.as_mut() else {
                    return;
                };
                // Only for the versions it diffed against (a re-read brings new ones).
                if !view
                    .old_texts
                    .as_ref()
                    .is_some_and(|o| std::sync::Arc::ptr_eq(o, &for_texts))
                {
                    return;
                }
                view.marks_job = false;
                view.apply_marks(&marks);
                view.marks_revision = revision;
                if std::env::var_os("CONCEDE_FRAME_TRACE").is_some() {
                    eprintln!(
                        "concede: live marks in {:.1}ms",
                        crate::millis(started.elapsed())
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// After an edit, colour the text again in the background (a full tree-sitter parse).
    /// Until it's back, lines keep the colours of the same text (`Colors::spans`).
    pub(crate) fn update_colors(&mut self, cx: &mut Context<Self>) {
        let ws_id = self.ws.id;
        let Some(view) = self.ws.code_view.as_mut() else {
            return;
        };
        let (Some(buffer), Some(_)) = (&view.buffer, &view.colors) else {
            return;
        };
        if view.colors_job || buffer.revision() == view.colors_revision {
            return;
        }
        let revision = buffer.revision();
        let text = buffer.lines().collect::<Vec<_>>().join("\n");
        let path = view.path.clone();
        view.colors_job = true;
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let for_path = path.clone();
            let colors =
                cx.background_executor()
                    .spawn(async move {
                        crate::colors::Colors::of(std::path::Path::new(&for_path), &text)
                    })
                    .await;
            let _ = this.update(cx, |this, cx| {
                if this.ws.id != ws_id {
                    return;
                }
                let Some(view) = this.ws.code_view.as_mut().filter(|v| v.path == path) else {
                    return;
                };
                view.colors_job = false;
                if let Some(colors) = colors {
                    view.colors = Some(std::sync::Arc::new(colors));
                }
                view.colors_revision = revision;
                if std::env::var_os("CONCEDE_FRAME_TRACE").is_some() {
                    eprintln!(
                        "concede: colours in {:.1}ms",
                        crate::millis(started.elapsed())
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Measure the code font's cell width once (it's monospace).
    pub(crate) fn measure_cell(&mut self, window: &mut Window) {
        let mut geom = self.edit_geom.get();
        if geom.cell > 0.0 {
            return;
        }
        let font = gpui::font(crate::MONO_FONT);
        let id = window.text_system().resolve_font(&font);
        let font_size = window.rem_size() * 0.875; // `text_sm`
        geom.cell = window
            .text_system()
            .advance(id, font_size, '0')
            .map(|s| f32::from(s.width))
            .unwrap_or(8.4);
        self.edit_geom.set(geom);
    }

    fn offset_range(buffer: &TextBuffer, range: &Range<usize>) -> (Pos, Pos) {
        (
            buffer.offset_to_pos(range.start),
            buffer.offset_to_pos(range.end),
        )
    }
}

/// GPUI's text input: typed text, IME composition (marked text) and the caret's place
/// for the IME window. Offsets are UTF-16, as the platform speaks; `TextBuffer` converts.
impl EntityInputHandler for ConcedeRoot {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let buffer = self.edit_buffer()?;
        let (start, end) = Self::offset_range(buffer, &range);
        *adjusted_range = Some(buffer.pos_to_offset(start)..buffer.pos_to_offset(end));
        Some(buffer.text_range(start, end))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let buffer = self.edit_buffer()?;
        let selection = buffer.selection();
        let (start, end) = selection.range();
        Some(UTF16Selection {
            range: buffer.pos_to_offset(start)..buffer.pos_to_offset(end),
            reversed: selection.head < selection.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.ws
            .code_view
            .as_ref()
            .filter(|v| v.editing)?
            .marked
            .clone()
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(view) = self.ws.code_view.as_mut() {
            view.marked = None;
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_finding() {
            self.find_insert(text);
            cx.notify();
            return;
        }
        let Some(view) = self.ws.code_view.as_mut().filter(|v| v.editing) else {
            return;
        };
        let range = range.or(view.marked.take());
        let Some(buffer) = view.buffer.as_mut() else {
            return;
        };
        match range {
            Some(range) => {
                let (start, end) = Self::offset_range(buffer, &range);
                buffer.replace(start, end, text);
            }
            None => buffer.insert(text),
        }
        self.caret_follow();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The find bar shows no composition; the committed text arrives by
        // `replace_text_in_range`.
        if self.is_finding() {
            return;
        }
        let Some(view) = self.ws.code_view.as_mut().filter(|v| v.editing) else {
            return;
        };
        let marked = view.marked.take();
        let Some(buffer) = view.buffer.as_mut() else {
            return;
        };
        let range = range.or(marked).unwrap_or_else(|| {
            let (start, end) = buffer.selection().range();
            buffer.pos_to_offset(start)..buffer.pos_to_offset(end)
        });
        let (start, end) = Self::offset_range(buffer, &range);
        let at = buffer.pos_to_offset(start);
        buffer.replace(start, end, new_text);
        let len = new_text.encode_utf16().count();
        if let Some(selected) = new_selected_range {
            let anchor = buffer.offset_to_pos(at + selected.start);
            let head = buffer.offset_to_pos(at + selected.end);
            buffer.set_selection(Selection { anchor, head });
        }
        view.marked = (len > 0).then(|| at..at + len);
        self.caret_follow();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cell = self.edit_geom.get().cell;
        let offset = self.ws.code_view_scroll.offset();
        let buffer = self.edit_buffer()?;
        let pos = buffer.offset_to_pos(range_utf16.start);
        let x = x_of(buffer, pos, cell);
        let y = pos.line as f32 * CODE_ROW;
        Some(Bounds::new(
            point(
                element_bounds.origin.x + offset.x + px(x),
                element_bounds.origin.y + offset.y + px(y),
            ),
            size(px(cell), px(CODE_ROW)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        at: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let pos = self.edit_pos_at(at)?;
        let buffer = self.edit_buffer()?;
        Some(buffer.pos_to_offset(pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_maps_to_a_line_and_a_column() {
        let buffer = TextBuffer::new("ab\n\tcd\né!\n");
        let cell = 10.0;
        let at = |x: f32, y: f32| pos_at(&buffer, x, y, cell);
        // Row 0, the gutter: column 0.
        assert_eq!(at(5.0, 5.0), Pos { line: 0, col: 0 });
        // Between "a" and "b".
        assert_eq!(at(TEXT_X + 10.0, 5.0), Pos { line: 0, col: 1 });
        // Past the end of a line: its end.
        assert_eq!(at(TEXT_X + 500.0, 5.0), Pos { line: 0, col: 2 });
        // Row 1 starts with a tab (4 columns): column 4 is "c", byte 1.
        assert_eq!(at(TEXT_X + 40.0, CODE_ROW + 1.0), Pos { line: 1, col: 1 });
        // Multi-byte: after "é" is byte 2.
        assert_eq!(
            at(TEXT_X + 10.0, 2.0 * CODE_ROW + 1.0),
            Pos { line: 2, col: 2 }
        );
        // Below the last line: the last line.
        assert_eq!(at(TEXT_X, 99.0 * CODE_ROW).line, buffer.line_count() - 1);
        assert_eq!(x_of(&buffer, Pos { line: 1, col: 1 }, cell), TEXT_X + 40.0);
    }
}
