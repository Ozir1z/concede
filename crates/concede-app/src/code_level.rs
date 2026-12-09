//! Level 4, Code (ADR 0020, ADR 0022): one file, with the branch's diff drawn inline —
//! added and changed lines marked in the gutter, removed lines as ghost rows where they
//! used to be — and the zoomed-into node's lines highlighted. Reached by zooming into a
//! Level 3 node, or straight from the Changes list. Read-only until the editor (step C).
//!
//! The file is read on a background task; its diff comes from the change set already in
//! memory ([`BranchDiffs`]), so opening runs no git. When the change set isn't there yet, or
//! the file was modified after it was read, the text shows at once and the marks follow when
//! a fresh change set arrives. State transitions stay synchronous: `request_code` queues a
//! read and the next render — which every action triggers — starts it, so the many sync
//! callers (keys, level bar, snapshots) don't all need a `Context`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use concede_core::line_diff::{LiveMarks, live_marks, unapply};
use concede_core::{BranchDiffs, CodeMap, DiffHunk, FileStamp, RepoPath, TextBuffer};
use gpui::{
    AnyElement, Context, ListHorizontalSizingBehavior, div, point, prelude::*, px, rgb,
    uniform_list,
};

use crate::map_view::ChangeLayer;
use crate::workspace::ZoomLevel;
use crate::{
    CODE_BG, CODE_HIGHLIGHT, ConcedeRoot, DIVIDER, FAINT, MONO_FONT, MUTED, TEXT, centered_message,
    horizontal_scrollbar, vertical_scrollbar,
};

/// One code row's height, so scrolling to a row is exact.
pub(crate) const CODE_ROW: f32 = 20.0;
/// Rows of context kept above a line we scroll to.
const SCROLL_CONTEXT: usize = 4;

/// Added/changed lines: the change heat's amber (see `heat.rs`) for uncommitted work, a
/// quieter amber for what the branch already committed (ADR 0022).
const ADDED_MARK: u32 = 0xe5b567;
const ADDED_BG: u32 = 0x332d22;
const COMMITTED_MARK: u32 = 0x7a6a4c;
const COMMITTED_BG: u32 = 0x27251f;
/// Removed lines: a muted red, so ghosts read as "no longer here".
const REMOVED_MARK: u32 = 0xc9625b;
const REMOVED_BG: u32 = 0x2e2224;
const REMOVED_TEXT: u32 = 0xb58a86;

/// How a row relates to the diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowChange {
    None,
    /// Added or changed in the change set; `live` when uncommitted.
    Added {
        live: bool,
    },
    /// A removed line, shown as a ghost row (it has no line number).
    Removed,
}

/// One row of Level 4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodeRow {
    /// The line number in the current file; `None` for a removed (ghost) line.
    pub(crate) number: Option<u32>,
    pub(crate) text: String,
    pub(crate) change: RowChange,
    /// Inside the node that was zoomed into.
    pub(crate) focus: bool,
}

/// Level 4's content.
pub(crate) struct CodeView {
    pub(crate) path: String,
    /// What was zoomed into (`OrderService.Cancel`), or the file name.
    pub(crate) title: String,
    /// The zoomed-into node's lines, if opened from a node.
    pub(crate) focus: Option<(u32, u32)>,
    /// Shared with the list's row closure, which must own what it draws.
    pub(crate) rows: Arc<Vec<CodeRow>>,
    /// The row with the longest text, which sets the scrollable width.
    longest: usize,
    /// Where the marks stand.
    marks: Marks,
    /// The first row of each change, in order, for `n`/`p`.
    pub(crate) hunk_rows: Vec<usize>,
    /// What the diff is measured against, for the footer.
    pub(crate) base_label: String,
    /// Uncommitted rows among the changes, for the footer.
    pub(crate) live_changes: usize,
    /// Shown instead of the code when the file couldn't be read.
    pub(crate) problem: Option<String>,
    /// The editable text (ADR 0026). `None` when the file couldn't be read. Once it has
    /// unsaved changes it is the truth for this file: re-reads never replace it.
    pub(crate) buffer: Option<TextBuffer>,
    /// The file's size and modified time when it was read, to tell whether it changed on
    /// disk since (an agent may be editing it).
    pub(crate) stamp: Option<FileStamp>,
    /// The file changed on disk while this view held unsaved changes.
    pub(crate) disk_changed: bool,
    /// The caret is in the file and typing edits it (`Enter` or a click; `Esc` stops).
    pub(crate) editing: bool,
    /// The IME's composing (marked) text, as UTF-16 offsets.
    pub(crate) marked: Option<std::ops::Range<usize>>,
    /// Each line's diff mark (index = 0-based line), for the editing view, which draws no
    /// ghost rows. Shown while the buffer is unmodified; marks that follow typing are 7c.
    pub(crate) line_marks: Vec<RowChange>,
    /// A save is being written.
    pub(crate) saving: bool,
    /// How the last save went, for the footer.
    pub(crate) save_note: Option<SaveNote>,
    /// The file at the branch base and at HEAD, rebuilt from the change set, so the marks
    /// follow typing (`live_marks`). `None` while there are no fitting marks.
    pub(crate) old_texts: Option<Arc<OldTexts>>,
    /// Per gap above each line (and one after the last): lines were removed there.
    pub(crate) removed_above: Vec<bool>,
    /// Separate changes against the base, as of `marks_revision`.
    pub(crate) live_hunks: usize,
    /// The buffer revision `line_marks` were worked out for.
    pub(crate) marks_revision: u64,
    /// A marks update is running in the background.
    pub(crate) marks_job: bool,
    /// Syntax colours (C# only), as of `colors_revision`.
    pub(crate) colors: Option<Arc<crate::colors::Colors>>,
    pub(crate) colors_revision: u64,
    /// A colour update is running in the background.
    pub(crate) colors_job: bool,
    /// The find bar, while it's open.
    pub(crate) find: Option<crate::find::FindState>,
    /// The query the find bar had when it last closed.
    pub(crate) last_query: String,
}

/// A file's earlier versions, for diffing the buffer against in memory.
pub(crate) struct OldTexts {
    /// Where the change set starts: the branch base, or HEAD.
    pub(crate) base: Vec<String>,
    /// HEAD, when the base isn't HEAD.
    pub(crate) head: Option<Vec<String>>,
}

/// A file's unsaved changes while it's off screen: put aside when another file opens or
/// Level 4 closes, taken back when the file opens again.
pub(crate) struct Unsaved {
    pub(crate) buffer: TextBuffer,
    /// The stamp the edits started from.
    pub(crate) stamp: Option<FileStamp>,
    pub(crate) disk_changed: bool,
    pub(crate) saving: bool,
    pub(crate) save_note: Option<SaveNote>,
}

impl crate::workspace::Workspace {
    /// Take the view off screen, keeping its unsaved changes in `unsaved`.
    pub(crate) fn put_aside_code_view(&mut self) {
        let Some(view) = self.code_view.take() else {
            return;
        };
        if let Some(buffer) = view.buffer.filter(|b| b.is_modified() || view.saving) {
            self.unsaved.insert(
                view.path,
                Unsaved {
                    buffer,
                    stamp: view.stamp,
                    disk_changed: view.disk_changed,
                    saving: view.saving,
                    save_note: view.save_note,
                },
            );
        }
    }
}

/// How the last save went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SaveNote {
    Saving,
    /// Written, at this time of day.
    Saved(String),
    /// The file changed on disk since it was read: not written.
    Refused,
    Failed(String),
}

impl SaveNote {
    /// The footer's words, if any: "saved" only while there's nothing new to save.
    pub(crate) fn text(&self, modified: bool) -> Option<String> {
        match self {
            SaveNote::Saving => Some("saving…".to_owned()),
            SaveNote::Saved(_) if modified => None,
            SaveNote::Saved(at) => Some(format!("saved {at}")),
            SaveNote::Refused => Some(
                "not saved: the file changed on disk since you started · ctrl-s again overwrites it"
                    .to_owned(),
            ),
            SaveNote::Failed(error) => Some(format!("couldn't save: {error}")),
        }
    }
}

/// What a fresh read of the file on screen does to the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reload {
    /// Show the fresh read (nothing unsaved to lose).
    Replace,
    /// Keep the view and its unsaved changes; `disk_changed` when the file on disk is no
    /// longer the one the edits started from.
    KeepEdits { disk_changed: bool },
}

/// Decide what a fresh read of `new_path` does to the view of `old_path`, whose buffer has
/// unsaved changes when `old_modified`. A refresh must never reload over a modified
/// buffer (the change set re-reads every 2 s in a live run, and on every watcher event).
/// Pure, so it's unit-tested.
pub(crate) fn reload(
    old_path: &str,
    old_modified: bool,
    old_stamp: Option<FileStamp>,
    new_path: &str,
    new_stamp: Option<FileStamp>,
) -> Reload {
    if old_path != new_path || !old_modified {
        return Reload::Replace;
    }
    Reload::KeepEdits {
        disk_changed: old_stamp != new_stamp,
    }
}

/// Whether a view's change marks can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marks {
    Shown,
    /// Waiting for the change set's first read.
    Waiting,
    /// The file is newer than the change set, which has to be read again.
    Stale,
}

/// The row to put at the top after a view's rows were rebuilt, so what the reader was
/// looking at stays put: the row with the same line number as the old top row, or the
/// nearest numbered row below it (ghost rows come and go).
fn same_place(old: &[CodeRow], top: usize, new: &[CodeRow]) -> usize {
    let Some(line) = old.iter().skip(top).find_map(|r| r.number) else {
        return new.len().saturating_sub(1);
    };
    new.iter()
        .position(|r| r.number.is_some_and(|n| n >= line))
        .unwrap_or(new.len().saturating_sub(1))
}

impl CodeView {
    /// Take marks worked out by `live_marks` as the editing view's.
    pub(crate) fn apply_marks(&mut self, marks: &LiveMarks) {
        self.line_marks = marks
            .added
            .iter()
            .map(|added| match added {
                Some(live) => RowChange::Added { live: *live },
                None => RowChange::None,
            })
            .collect();
        self.removed_above.clone_from(&marks.removed_above);
        self.live_hunks = marks.changes;
    }

    /// The row to scroll to on open: the focus's first line, else the first change.
    fn landing_row(&self) -> usize {
        let focus_row = self.focus.and_then(|(start, _)| {
            self.rows
                .iter()
                .position(|r| r.number.is_some_and(|n| n >= start))
        });
        focus_row
            .or_else(|| self.hunk_rows.first().copied())
            .unwrap_or(0)
    }
}

/// A queued Level 4 read.
#[derive(Debug, Clone)]
pub(crate) struct CodeRequest {
    pub(crate) path: RepoPath,
    pub(crate) title: String,
    pub(crate) focus: Option<(u32, u32)>,
    /// `None` while the change set is being read.
    pub(crate) diffs: Option<Arc<BranchDiffs>>,
    /// Only uncommitted changes, instead of both layers.
    pub(crate) uncommitted_only: bool,
    pub(crate) base_label: String,
    /// Rebuilding the file already shown: keep the reader's place.
    pub(crate) keep_place: bool,
}

/// Lay out a file's rows with its diff: each hunk's removed lines go as ghost rows just
/// before where they were (before the hunk's first new line, or — for a pure deletion —
/// after the line git anchors it to), and its new lines are marked added — live when
/// `live_hunks` (the uncommitted diff, or `None` when everything is live) covers them.
/// Also returns each hunk's first row, for `n`/`p`. Pure, so it's unit-tested.
pub(crate) fn build_rows(
    content: &str,
    hunks: &[DiffHunk],
    live_hunks: Option<&[DiffHunk]>,
    focus: Option<(u32, u32)>,
) -> (Vec<CodeRow>, Vec<usize>) {
    let live: Option<BTreeSet<u32>> = live_hunks.map(|hunks| {
        hunks
            .iter()
            .flat_map(|h| h.hunk.new_start..h.hunk.new_start + h.hunk.new_lines)
            .collect()
    });
    let is_live = |n: u32| live.as_ref().is_none_or(|set| set.contains(&n));
    let mut added: BTreeSet<u32> = BTreeSet::new();
    let mut ghosts: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
    let mut anchors: BTreeSet<u32> = BTreeSet::new();
    for h in hunks {
        let hunk = &h.hunk;
        added.extend(hunk.new_start..hunk.new_start + hunk.new_lines);
        // The line the hunk shows up before: its first new line, or for a pure deletion
        // (`+N,0`, "after line N") the line after N.
        let anchor = if hunk.new_lines > 0 {
            hunk.new_start
        } else {
            hunk.new_start + 1
        };
        anchors.insert(anchor);
        ghosts
            .entry(anchor)
            .or_default()
            .extend(h.removed.iter().map(String::as_str));
    }
    let in_focus = |n: u32| focus.is_some_and(|(start, end)| n >= start && n <= end);
    let mut rows: Vec<CodeRow> = Vec::new();
    let mut hunk_rows: Vec<usize> = Vec::new();
    let ghost_rows = |rows: &mut Vec<CodeRow>, texts: &[&str]| {
        rows.extend(texts.iter().map(|t| CodeRow {
            number: None,
            text: non_empty(t),
            change: RowChange::Removed,
            focus: false,
        }));
    };
    let mut last = 0;
    for (i, line) in content.lines().enumerate() {
        let number = i as u32 + 1;
        last = number;
        if anchors.contains(&number) {
            hunk_rows.push(rows.len());
        }
        if let Some(texts) = ghosts.get(&number) {
            ghost_rows(&mut rows, texts);
        }
        rows.push(CodeRow {
            number: Some(number),
            text: non_empty(line),
            change: if added.contains(&number) {
                RowChange::Added {
                    live: is_live(number),
                }
            } else {
                RowChange::None
            },
            focus: in_focus(number),
        });
    }
    // Deletions at the very end of the file anchor past its last line.
    for (&anchor, texts) in ghosts.range(last + 1..) {
        if anchors.contains(&anchor) {
            hunk_rows.push(rows.len());
        }
        ghost_rows(&mut rows, texts);
    }
    (rows, hunk_rows)
}

/// Keep a row non-empty so blank lines still take a row's height.
fn non_empty(text: &str) -> String {
    if text.is_empty() {
        " ".to_owned()
    } else {
        text.to_owned()
    }
}

/// Read a file and lay it out with the hunks in memory. Blocking (a file read): run on the
/// background executor.
fn load_code(root: &Path, request: CodeRequest) -> CodeView {
    let mut view = CodeView {
        path: request.path.to_string(),
        title: request.title,
        focus: request.focus,
        rows: Arc::default(),
        longest: 0,
        marks: Marks::Waiting,
        hunk_rows: Vec::new(),
        base_label: request.base_label,
        live_changes: 0,
        problem: None,
        buffer: None,
        stamp: None,
        disk_changed: false,
        editing: false,
        marked: None,
        line_marks: Vec::new(),
        saving: false,
        save_note: None,
        old_texts: None,
        removed_above: Vec::new(),
        live_hunks: 0,
        marks_revision: 0,
        marks_job: false,
        colors: None,
        colors_revision: 0,
        colors_job: false,
        find: None,
        last_query: String::new(),
    };
    let file = root.join(request.path.as_str());
    // The stamp first: an edit landing during the read then shows as a change on disk.
    view.stamp = FileStamp::of(&file);
    let content = match std::fs::read(&file) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(_) => {
                view.problem = Some(format!("{} isn't a text file.", view.path));
                return view;
            }
        },
        Err(error) => {
            view.problem = Some(format!("Couldn't read {}: {error}", view.path));
            return view;
        }
    };
    view.buffer = Some(TextBuffer::new(&content));
    view.colors = crate::colors::Colors::of(Path::new(&view.path), &content).map(Arc::new);
    let (mut hunks, mut live): (&[DiffHunk], Option<&[DiffHunk]>) = (&[], None);
    if let Some(diffs) = &request.diffs {
        // Checked after reading the text, so an edit in between is caught too. Marks that
        // may not fit the text would point at the wrong lines: better none for a moment.
        if diffs.is_stale(root, &request.path) {
            view.marks = Marks::Stale;
        } else {
            view.marks = Marks::Shown;
            let uncommitted = diffs.uncommitted(&request.path);
            if request.uncommitted_only {
                hunks = uncommitted;
            } else {
                hunks = diffs.changes(&request.path);
                live = Some(uncommitted);
            }
        }
    }
    let (rows, hunk_rows) = build_rows(&content, hunks, live, request.focus);
    // The file as it was, rebuilt from the hunks: the editing view diffs against it.
    let rebuilt = view
        .buffer
        .as_ref()
        .filter(|_| view.marks == Marks::Shown)
        .and_then(|buffer| {
            let current: Vec<&str> = buffer.lines().collect();
            let base = unapply(&current, hunks)?;
            let head = match live {
                Some(live) => Some(unapply(&current, live)?),
                None => None,
            };
            let marks = live_marks(&current, &base, head.as_deref());
            Some((OldTexts { base, head }, marks, buffer.revision()))
        });
    if let Some((old, marks, revision)) = rebuilt {
        view.apply_marks(&marks);
        view.marks_revision = revision;
        view.old_texts = Some(Arc::new(old));
    }
    view.live_changes = rows
        .iter()
        .filter(|r| r.change == RowChange::Added { live: true })
        .count();
    view.longest = (0..rows.len())
        .max_by_key(|&i| rows[i].text.len())
        .unwrap_or(0);
    view.rows = Arc::new(rows);
    view.hunk_rows = hunk_rows;
    view
}

/// The request for zooming into the node at `path` of `map`: its file, its lines, and a
/// dotted title. `None` for a namespace (no single place to show).
pub(crate) fn node_request(
    map: &CodeMap,
    path: &[usize],
) -> Option<(RepoPath, String, (u32, u32))> {
    let node = map.node(path)?;
    if node.kind.is_namespace() {
        return None;
    }
    let location = node.locations.first()?;
    let title = map
        .ancestry(path)
        .iter()
        .filter(|n| !n.kind.is_namespace())
        .map(|n| n.name.as_str())
        .collect::<Vec<_>>()
        .join(".");
    Some((
        location.path.clone(),
        title,
        (location.lines.start, location.lines.end),
    ))
}

/// One row: line number, change gutter, text.
/// `agent_mark` colours the added lines' gutter: the agent that changed the file, in an
/// agent run's workspace (ADR 0028).
fn code_row(
    row: &CodeRow,
    agent_mark: Option<u32>,
    spans: Option<&[concede_core::highlight::StyleSpan]>,
) -> AnyElement {
    let (mark, bg) = match row.change {
        RowChange::Added { live: true } => (Some(agent_mark.unwrap_or(ADDED_MARK)), Some(ADDED_BG)),
        RowChange::Added { live: false } => (
            Some(agent_mark.unwrap_or(COMMITTED_MARK)),
            Some(COMMITTED_BG),
        ),
        RowChange::Removed => (Some(REMOVED_MARK), Some(REMOVED_BG)),
        RowChange::None => (None, None),
    };
    let bg = if row.focus && row.change != RowChange::Removed {
        Some(CODE_HIGHLIGHT)
    } else {
        bg
    };
    let text_color = match (row.change, row.focus) {
        (RowChange::Removed, _) => REMOVED_TEXT,
        (RowChange::Added { live: true }, _) | (_, true) => TEXT,
        _ => MUTED,
    };
    div()
        .flex()
        .w_full()
        .h(px(CODE_ROW))
        .when_some(bg, |d, bg| d.bg(rgb(bg)))
        .child(
            div()
                .w(px(52.0))
                .flex_none()
                .pr_2()
                .text_right()
                .text_color(rgb(FAINT))
                .child(row.number.map(|n| n.to_string()).unwrap_or_default()),
        )
        // The change gutter: a slim bar in the change's colour.
        .child(
            div()
                .w(px(3.0))
                .flex_none()
                .mr_3()
                .when_some(mark, |d, mark| d.bg(rgb(mark))),
        )
        .child(
            div()
                .flex_none()
                .pr_4()
                .whitespace_nowrap()
                .text_color(rgb(text_color))
                .child(crate::colors::styled(row.text.clone(), spans, None)),
        )
        .into_any_element()
}

impl ConcedeRoot {
    /// Zoom from the selected Level 3 node into its code. `false` when it has no single
    /// place to show (a namespace).
    pub(crate) fn open_code(&mut self) -> bool {
        let Some(map) = self.ws.structure() else {
            return false;
        };
        let Some((path, title, focus)) = node_request(map, &self.ws.map_selected) else {
            return false;
        };
        self.ws.code_from = ZoomLevel::Structure;
        self.request_code(path, title, Some(focus));
        true
    }

    /// `c` in the Stories view: the selected decision's first file at Level 4, on its
    /// changed lines, typing (ADR 0026; this replaces ADR 0009's code mode). Esc goes back to
    /// the Stories view. `false` when the decision has no file on disk.
    pub(crate) fn code_from_story(&mut self) -> bool {
        if self.viewing_run() {
            return false;
        }
        let Some(detail) = self.ws.data.details.get(self.ws.selected) else {
            return false;
        };
        let Some(file) = detail.files.iter().find(|f| f.note.is_none()) else {
            return false;
        };
        let Ok(path) = RepoPath::new(&file.path) else {
            return false;
        };
        let changed = file.code.iter().filter(|l| l.highlighted).map(|l| l.number);
        let focus = changed.clone().min().zip(changed.max());
        let title = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .to_owned();
        if self.ws.zoom != ZoomLevel::Code {
            self.ws.code_from = self.ws.zoom;
        }
        self.ws.view = crate::View::Map;
        self.request_code(path, title, focus);
        self.ws.code_from_stories = true;
        self.ws.type_on_open = true;
        true
    }

    /// Open a file at Level 4 (from the Changes list or the tree), returning to the level
    /// it was opened from, and select its project there.
    pub(crate) fn open_file(&mut self, path: RepoPath) {
        if self.ws.zoom != ZoomLevel::Code {
            self.ws.code_from = self.ws.zoom;
        }
        let title = path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or(path.as_str())
            .to_owned();
        self.select_owner(&path);
        self.request_code(path, title, None);
    }

    /// Select the project that owns `path` on the map, and its first type on Level 3 when
    /// zoomed in there, so zooming out lands where the file is. A file outside any project
    /// leaves the selection alone.
    fn select_owner(&mut self, path: &RepoPath) {
        if let Some(arch) = self.ws.arch() {
            let Some(owner) = arch.components.owner_of(path.as_str()) else {
                return;
            };
            let owns = |i: &usize| {
                arch.nodes[*i]
                    .members
                    .iter()
                    .any(|&m| arch.components.components[m].id == owner.id)
            };
            let Some(pos) = arch.order.iter().position(owns) else {
                return;
            };
            let node = arch.order[pos];
            self.ws.arch_selected = Some(pos);
            if self.ws.component.is_none() {
                return;
            }
            self.ws.component = Some(node);
        }
        let Some(map) = self.ws.structure() else {
            return;
        };
        self.ws.map_selected = match map.first_type_in(path) {
            Some(found) => found,
            None if map.roots.is_empty() => Vec::new(),
            None => vec![0],
        };
    }

    /// The path of the file at Level 4, from the moment it is asked for.
    pub(crate) fn code_path(&self) -> Option<String> {
        match &self.ws.pending_code {
            Some(request) => Some(request.path.to_string()),
            None => self.ws.code_view.as_ref().map(|v| v.path.clone()),
        }
    }

    /// Switch to Level 4 and queue the read; `start_code_load` runs it at the next render.
    fn request_code(&mut self, path: RepoPath, title: String, focus: Option<(u32, u32)>) {
        self.ws.put_aside_code_view();
        self.ws.code_from_stories = false;
        self.ws.type_on_open = false;
        self.ws.code_empty = false;
        self.ws.code_hunk = 0;
        self.tree_follow(&path);
        self.queue_code(path, title, focus, false);
        self.ws.zoom = ZoomLevel::Code;
    }

    /// The change set arrived, was read again, or shows other layers: redo the marks of the
    /// file at Level 4, in place.
    pub(crate) fn refresh_code(&mut self) {
        if self.ws.zoom != ZoomLevel::Code {
            return;
        }
        if let Some(request) = self.ws.pending_code.take() {
            // Not started yet: ask again with what is known now.
            self.queue_code(
                request.path,
                request.title,
                request.focus,
                request.keep_place,
            );
        } else if let Some(view) = &self.ws.code_view
            && let Ok(path) = RepoPath::new(view.path.clone())
        {
            let (title, focus) = (view.title.clone(), view.focus);
            self.queue_code(path, title, focus, true);
        }
    }

    fn queue_code(
        &mut self,
        path: RepoPath,
        title: String,
        focus: Option<(u32, u32)>,
        keep_place: bool,
    ) {
        let layer = self.ws.change_layer;
        let (diffs, uncommitted_only, base_label) = match self.ws.heat() {
            Some(heat) if heat.layered() && layer == ChangeLayer::All => {
                (heat.diffs.clone(), false, heat.base_label())
            }
            // On the default branch everything is uncommitted anyway.
            Some(heat) => (heat.diffs.clone(), true, "uncommitted".to_owned()),
            None => (None, false, String::new()),
        };
        self.ws.code_generation += 1;
        self.ws.pending_code = Some(CodeRequest {
            path,
            title,
            focus,
            diffs,
            uncommitted_only,
            base_label,
            keep_place,
        });
        self.primed = false;
    }

    /// Start a queued Level 4 read on the background executor (called from render).
    pub(crate) fn start_code_load(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.ws.pending_code.take() else {
            return;
        };
        let started = Instant::now();
        let root: PathBuf = self.ws.root.clone();
        let generation = self.ws.code_generation;
        let ws_id = self.ws.id;
        let keep_place = request.keep_place;
        cx.spawn(async move |this, cx| {
            let view = cx
                .background_executor()
                .spawn(async move { load_code(&root, request) })
                .await;
            // `this` is weak: if the window closed meanwhile, the update just fails.
            let _ = this.update(cx, |this, cx| {
                if this.ws.id != ws_id
                    || this.ws.code_generation != generation
                    || this.ws.zoom != ZoomLevel::Code
                {
                    return; // another workspace, a newer read started, or we left Level 4
                }
                if std::env::var_os("CONCEDE_FRAME_TRACE").is_some() {
                    eprintln!(
                        "concede: code opened in {:.1}ms ({:?}, {} rows)",
                        crate::millis(started.elapsed()),
                        view.marks,
                        view.rows.len()
                    );
                }
                // A rebuild that found the file stale again waits for the next open, so a
                // file that keeps changing can't keep git running.
                let read_again = view.marks == Marks::Stale && !keep_place;
                // The change set may have arrived while this was being read.
                let missed = view.marks == Marks::Waiting && this.ws.heat().is_some();
                this.show_code(view, keep_place);
                if missed {
                    this.refresh_code();
                }
                if read_again {
                    this.start_changes_load(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Put a read view on screen: at its landing row, or where the reader was. A view with
    /// unsaved changes stays as it is (see [`reload`]).
    fn show_code(&mut self, view: CodeView, keep_place: bool) {
        if let Some(old) = &mut self.ws.code_view {
            let modified = old.buffer.as_ref().is_some_and(TextBuffer::is_modified);
            if let Reload::KeepEdits { disk_changed } =
                reload(&old.path, modified, old.stamp, &view.path, view.stamp)
            {
                old.disk_changed |= disk_changed;
                self.primed = false;
                return;
            }
        }
        let mut view = view;
        if let Some(held) = self.ws.unsaved.remove(&view.path) {
            // Edits from before: they win over the fresh read, which only tells whether the
            // file changed on disk meanwhile.
            view.disk_changed = held.disk_changed || held.stamp != view.stamp;
            view.stamp = held.stamp;
            view.buffer = Some(held.buffer);
            view.saving = held.saving;
            view.save_note = held.save_note;
        }
        if self
            .ws
            .code_view
            .as_ref()
            .is_some_and(|o| o.path != view.path)
        {
            self.ws.put_aside_code_view();
        }
        if let Some(old) = self.ws.code_view.as_mut().filter(|o| o.path == view.path) {
            // A re-read of the same file (after a save, or someone else's edit): keep the
            // caret, and the undo history too when the text is what we hold.
            if let (Some(held), Some(fresh)) = (old.buffer.take(), view.buffer.as_mut()) {
                if held.to_bytes() == fresh.to_bytes() {
                    *fresh = held;
                } else {
                    let s = held.selection();
                    fresh.set_selection(concede_core::Selection {
                        anchor: fresh.clip(s.anchor),
                        head: fresh.clip(s.head),
                    });
                }
            }
            view.saving = old.saving;
            view.save_note = old.save_note.take();
            if old.editing {
                // The editing view's rows are the buffer's lines: the scroll stays.
                view.editing = true;
                self.ws.code_view = Some(view);
                self.primed = false;
                return;
            }
        }
        let handle = &self.ws.code_view_scroll;
        let offset = handle.offset();
        let old = self.ws.code_view.as_ref().filter(|_| keep_place);
        let target = match old {
            Some(old) => {
                let scrolled = (-f32::from(offset.y)).max(0.0);
                let top = (scrolled / CODE_ROW) as usize;
                let place = same_place(&old.rows, top, &view.rows) as f32 * CODE_ROW;
                point(offset.x, px(-(place + scrolled % CODE_ROW)))
            }
            None => {
                let top = view.landing_row().saturating_sub(SCROLL_CONTEXT) as f32 * CODE_ROW;
                point(px(0.0), px(-top))
            }
        };
        handle.set_offset(target);
        let from = if old.is_some() {
            (-f32::from(target.y) / CODE_ROW) as usize
        } else {
            view.landing_row()
        };
        self.ws.code_hunk = view.hunk_rows.iter().position(|&r| r >= from).unwrap_or(0);
        let caret = view.focus.map(|(start, _)| concede_core::Pos {
            line: start.saturating_sub(1) as usize,
            col: 0,
        });
        self.ws.code_view = Some(view);
        if std::mem::take(&mut self.ws.type_on_open) {
            self.start_editing(caret);
        }
        self.primed = false;
    }

    /// Back from Level 4 to where it was opened from.
    pub(crate) fn close_code(&mut self) {
        self.ws.put_aside_code_view();
        self.ws.pending_code = None;
        self.ws.code_generation += 1;
        self.ws.tree.focused = false;
        self.ws.code_empty = false;
        self.ws.zoom = self.ws.code_from;
        if std::mem::take(&mut self.ws.code_from_stories) {
            self.ws.view = crate::View::Stories;
        }
        if self.ws.zoom == ZoomLevel::Architecture {
            self.arch_reveal_selected();
        }
        if self.ws.zoom == ZoomLevel::Structure {
            self.ws.map_reveal.set(true);
        }
        self.primed = false;
    }

    /// The footer's note on what typing does here.
    fn code_mode_hint(&self) -> String {
        if self.viewing_run() {
            return "read-only: an agent run".to_owned();
        }
        let caret = self
            .ws
            .code_view
            .as_ref()
            .filter(|v| v.editing)
            .and_then(|v| v.buffer.as_ref())
            .map(|b| {
                let c = b.caret();
                // The column as seen: tabs expanded, one per character.
                let column = concede_core::text_buffer::visual_column(
                    b.line(c.line),
                    c.col,
                    crate::editor::TAB,
                );
                (c.line + 1, column + 1)
            });
        let hint = match (caret, self.code_modified()) {
            (Some((l, c)), true) => format!("{l}:{c} · unsaved · esc: stop typing"),
            (Some((l, c)), false) => format!("{l}:{c} · esc: stop typing"),
            (None, true) => "unsaved · enter or click: type".to_owned(),
            (None, false) => "enter or click: type".to_owned(),
        };
        match self.ws.unsaved.len() {
            0 => hint,
            1 => format!("1 other file unsaved · {hint}"),
            n => format!("{n} other files unsaved · {hint}"),
        }
    }

    /// `n`/`p` at Level 4: scroll to the next or previous change.
    pub(crate) fn code_change_step(&mut self, delta: isize) {
        let Some(view) = &self.ws.code_view else {
            return;
        };
        if view.hunk_rows.is_empty() {
            return;
        }
        let last = view.hunk_rows.len() - 1;
        let next = (self.ws.code_hunk as isize + delta).clamp(0, last as isize) as usize;
        self.ws.code_hunk = next;
        let top = view.hunk_rows[next].saturating_sub(SCROLL_CONTEXT) as f32 * CODE_ROW;
        self.ws
            .code_view_scroll
            .set_offset(point(px(0.0), px(-top)));
    }

    /// Level 4: the solution tree, and the code beside it.
    pub(crate) fn code_level_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .children(self.tree_panel(cx))
            .child(
                div()
                    .id("code-area")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                        this.ws.tree.focused = false;
                        cx.notify();
                    }))
                    .child(self.code_view_pane(cx)),
            )
            .into_any_element()
    }

    /// The code with its diff, read-only.
    fn code_view_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = &self.ws.code_view else {
            let message = match self.ws.code_empty {
                true if self.ws.tree.shown => "Pick a file in the tree.",
                true => "No file open. ctrl-b shows the tree.",
                false => "Reading…",
            };
            return centered_message(message.to_owned());
        };
        if let Some(problem) = &view.problem {
            return centered_message(problem.clone());
        }
        // Only the rows in view are built, so a long file costs no more than a short one.
        let rows = view.rows.clone();
        // In a run's workspace, a file one agent changed carries that agent's colour.
        let by = self.ws.run.as_ref().and_then(|_| {
            let edited: Vec<usize> = self
                .team
                .agents_on([view.path.as_str()])
                .into_iter()
                .filter(|&(_, edited)| edited)
                .map(|(i, _)| i)
                .collect();
            let run = self.team.run()?;
            match edited.as_slice() {
                [one] => Some((
                    crate::team_view::agent_color(*one),
                    run.agents[*one].role.clone(),
                )),
                _ => None,
            }
        });
        let agent_mark = by.as_ref().map(|(color, _)| *color);
        let colors = view.colors.clone();
        // Typing, or holding unsaved changes: the rows come from the buffer (no ghosts).
        let editing_rows = view.editing || self.code_modified();
        let code = if editing_rows {
            let lines = view.buffer.as_ref().map_or(0, TextBuffer::line_count);
            uniform_list(
                "code-edit",
                lines,
                cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                    this.edit_rows(range)
                }),
            )
            .with_width_from_item(Some(self.edit_longest()))
        } else {
            uniform_list("code-view", rows.len(), move |range, _window, _cx| {
                rows[range]
                    .iter()
                    .map(|r| {
                        let spans = r
                            .number
                            .and_then(|n| colors.as_ref()?.spans(n as usize - 1, None));
                        code_row(r, agent_mark, spans)
                    })
                    .collect()
            })
            .with_width_from_item(Some(view.longest))
        }
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&self.ws.code_list_scroll)
        .size_full()
        .font_family(MONO_FONT)
        .text_sm()
        .bg(rgb(CODE_BG));
        // The list's bounds for the mouse and the input handler; while typing, the input
        // handler is registered here each frame (GPUI asks for it during paint).
        let geom = self.edit_geom.clone();
        let input = view.editing.then(|| (self.focus.clone(), cx.entity()));
        let measure = gpui::canvas(
            move |bounds, _window, _cx| {
                let mut g = geom.get();
                g.bounds = bounds;
                geom.set(g);
            },
            move |bounds, _, window, cx| {
                if let Some((focus, entity)) = input {
                    window.handle_input(&focus, gpui::ElementInputHandler::new(bounds, entity), cx);
                }
            },
        )
        .absolute()
        .size_full();
        // The scrollbars are drawn by us, so redraw when the list scrolls.
        let code = div()
            .relative()
            .size_full()
            .when(self.can_edit(), |d| d.cursor(gpui::CursorStyle::IBeam))
            .on_scroll(cx.listener(|_this, _ev, _window, cx| cx.notify()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _window, cx| {
                    if this.edit_mouse_down(ev) {
                        this.ws.tree.focused = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _window, cx| {
                if ev.pressed_button == Some(gpui::MouseButton::Left)
                    && this.edit_mouse_drag(ev.position)
                {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.edit_dragging = false;
                }),
            )
            .child(code)
            .child(measure)
            .children(self.find_bar());
        let editing_rows =
            view.editing || view.buffer.as_ref().is_some_and(TextBuffer::is_modified);
        let changes = if editing_rows {
            view.live_hunks
        } else {
            view.hunk_rows.len()
        };
        let live_note = match view.live_changes {
            0 => String::new(),
            n => format!(" · {n} line{} uncommitted", if n == 1 { "" } else { "s" }),
        };
        let modified = view.buffer.as_ref().is_some_and(TextBuffer::is_modified);
        let note = view.save_note.as_ref().and_then(|n| n.text(modified));
        let change_note = match changes {
            _ if note.is_some() => note.unwrap_or_default(),
            _ if view.disk_changed => {
                "the file changed on disk since you started editing".to_owned()
            }
            _ if view.marks != Marks::Shown && self.ws.changes_loading => {
                "reading changes…".to_owned()
            }
            _ if view.marks == Marks::Stale => {
                "file changed since the marks were read · reopen to see them".to_owned()
            }
            0 if view.base_label.is_empty() => String::new(),
            0 => format!("no changes ({})", view.base_label),
            n if editing_rows => format!(
                "{n} change{} ({})",
                if n == 1 { "" } else { "s" },
                view.base_label
            ),
            n => format!(
                "change {} of {n} ({}){live_note} · n/p: next/prev",
                (self.ws.code_hunk + 1).min(n),
                view.base_label
            ),
        };
        let location = match view.focus {
            Some((start, end)) => format!("{}:{start}-{end}", view.path),
            None => view.path.clone(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(code)
                    .children(vertical_scrollbar(&self.ws.code_view_scroll, cx))
                    .children(horizontal_scrollbar(&self.ws.code_view_scroll, cx)),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(DIVIDER))
                    .text_sm()
                    .child(div().text_color(rgb(TEXT)).child(view.title.clone()))
                    .child(div().text_color(rgb(FAINT)).child(location))
                    .children(by.map(|(color, role)| {
                        div().text_color(rgb(color)).child(format!("by {role}"))
                    }))
                    .child(div().flex_1())
                    .child(div().text_color(rgb(ADDED_MARK)).child(change_note))
                    .child(div().text_color(rgb(FAINT)).child(self.code_mode_hint())),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use concede_core::Hunk;

    #[test]
    fn unsaved_changes_are_put_aside_and_only_those() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("A.cs"), "class A {}\n").unwrap();
        std::fs::write(dir.path().join("B.cs"), "class B {}\n").unwrap();
        let request = |path: &str| CodeRequest {
            path: RepoPath::new(path).unwrap(),
            title: path.to_owned(),
            focus: None,
            diffs: None,
            uncommitted_only: false,
            base_label: String::new(),
            keep_place: false,
        };
        let mut ws =
            crate::workspace::Workspace::new(dir.path().to_path_buf(), crate::AppData::default());

        // An unmodified view leaves nothing behind.
        ws.code_view = Some(load_code(dir.path(), request("B.cs")));
        ws.put_aside_code_view();
        assert!(ws.code_view.is_none() && ws.unsaved.is_empty());

        // A modified one keeps its buffer and the stamp it started from.
        let mut view = load_code(dir.path(), request("A.cs"));
        let stamp = view.stamp;
        view.buffer.as_mut().unwrap().insert("// mine\n");
        ws.code_view = Some(view);
        ws.put_aside_code_view();
        let held = &ws.unsaved["A.cs"];
        assert_eq!(held.buffer.to_bytes(), b"// mine\nclass A {}\n");
        assert_eq!(held.stamp, stamp);
    }

    #[test]
    fn a_reload_never_replaces_unsaved_changes() {
        let t = std::time::SystemTime::UNIX_EPOCH;
        let stamp = |len, secs| {
            Some(FileStamp {
                len,
                modified: t + std::time::Duration::from_secs(secs),
            })
        };
        let read = stamp(10, 0);
        // Nothing unsaved, or another file: the fresh read replaces the view.
        assert_eq!(reload("A.cs", false, read, "A.cs", read), Reload::Replace);
        assert_eq!(reload("A.cs", true, read, "B.cs", read), Reload::Replace);
        // Unsaved changes stay; a file changed on disk says so.
        assert_eq!(
            reload("A.cs", true, read, "A.cs", read),
            Reload::KeepEdits {
                disk_changed: false
            }
        );
        assert_eq!(
            reload("A.cs", true, read, "A.cs", stamp(12, 5)),
            Reload::KeepEdits { disk_changed: true }
        );
        assert_eq!(
            reload("A.cs", true, read, "A.cs", None),
            Reload::KeepEdits { disk_changed: true },
            "deleted on disk"
        );
    }

    fn hunk(
        old_start: u32,
        old_lines: u32,
        new_start: u32,
        new_lines: u32,
        removed: &[&str],
    ) -> DiffHunk {
        DiffHunk {
            hunk: Hunk {
                old_start,
                old_lines,
                new_start,
                new_lines,
            },
            removed: removed.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Rows as compact strings: "3 x" for line 3 unchanged, "+3 x" added, "- x" removed.
    fn shape(rows: &[CodeRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match (r.change, r.number) {
                (RowChange::Removed, _) => format!("- {}", r.text),
                (RowChange::Added { live: true }, Some(n)) => format!("+{n} {}", r.text),
                (RowChange::Added { live: false }, Some(n)) => format!("c{n} {}", r.text),
                (_, Some(n)) => format!("{n} {}", r.text),
                (_, None) => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn a_change_shows_old_lines_before_the_new_ones() {
        let content = "a\nB\nc\n";
        let (rows, hunks) = build_rows(content, &[hunk(2, 1, 2, 1, &["b"])], None, None);
        assert_eq!(shape(&rows), vec!["1 a", "- b", "+2 B", "3 c"]);
        assert_eq!(hunks, vec![1]);
    }

    #[test]
    fn deletions_anchor_after_their_line_including_at_the_ends() {
        // Old: x a b y z ; new: a y. Deleted "x" at the top (after line 0), "b" after
        // line 1, "z" at the end (after line 2).
        let content = "a\ny\n";
        let hunks = [
            hunk(1, 1, 0, 0, &["x"]),
            hunk(3, 1, 1, 0, &["b"]),
            hunk(5, 1, 2, 0, &["z"]),
        ];
        let (rows, starts) = build_rows(content, &hunks, None, None);
        assert_eq!(shape(&rows), vec!["- x", "1 a", "- b", "2 y", "- z"]);
        assert_eq!(starts, vec![0, 2, 4]);
    }

    #[test]
    fn additions_are_marked_and_focus_is_kept() {
        let content = "a\nnew1\nnew2\nb\n";
        let (rows, starts) = build_rows(content, &[hunk(1, 0, 2, 2, &[])], None, Some((2, 4)));
        assert_eq!(shape(&rows), vec!["1 a", "+2 new1", "+3 new2", "4 b"]);
        assert_eq!(starts, vec![1]);
        assert_eq!(
            rows.iter().map(|r| r.focus).collect::<Vec<_>>(),
            vec![false, true, true, true]
        );
    }

    #[test]
    fn rebuilding_rows_keeps_the_line_at_the_top() {
        let content = "a\nB\nc\nd\n";
        let (plain, _) = build_rows(content, &[], None, None);
        let (marked, _) = build_rows(content, &[hunk(2, 2, 2, 1, &["b", "b2"])], None, None);
        // Two ghost rows appear above line 2: line 3 moves from row 2 to row 4 and back.
        assert_eq!(same_place(&plain, 2, &marked), 4);
        assert_eq!(same_place(&marked, 4, &plain), 2);
        // A ghost at the top gives its place to the line below it.
        assert_eq!(same_place(&marked, 1, &plain), 1);
        // A file that got shorter lands on its last row.
        assert_eq!(same_place(&plain, 3, &plain[..2]), 1);
        assert_eq!(same_place(&plain, 0, &[]), 0);
    }

    #[test]
    fn no_diff_is_just_the_file() {
        let (rows, starts) = build_rows("a\n\nc", &[], None, None);
        assert_eq!(shape(&rows), vec!["1 a", "2  ", "3 c"]);
        assert!(starts.is_empty());
    }

    #[test]
    fn uncommitted_lines_are_live_and_committed_ones_quiet() {
        // The branch added lines 2 and 4; only line 4 is uncommitted.
        let content = "a\nb\nc\nd\n";
        let branch = [hunk(1, 0, 2, 1, &[]), hunk(2, 0, 4, 1, &[])];
        let live = [hunk(3, 0, 4, 1, &[])];
        let (rows, _) = build_rows(content, &branch, Some(&live), None);
        assert_eq!(shape(&rows), vec!["1 a", "c2 b", "3 c", "+4 d"]);
    }
}
