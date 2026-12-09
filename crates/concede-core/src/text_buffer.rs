//! An editable text buffer for the Level 4 editor (ADR 0026).
//!
//! The text is kept as lines without their terminators, plus the terminator after each line
//! (`\n` or `\r\n`), so a file with mixed line endings, a byte-order mark or no final newline
//! is written back byte for byte. A final newline is simply an empty last line.
//!
//! Positions are `(line, byte column)`, always on a `char` boundary. The buffer has one
//! selection (an anchor and a head; the head is the caret), undo/redo that groups typing,
//! word and line moves, new-line indentation and find. It knows nothing about the screen:
//! the app maps positions to pixels and UTF-16 offsets.

use std::cmp::Ordering;
use std::fmt;

const BOM: &str = "\u{feff}";

/// A position in the buffer: a line and a byte offset into that line's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Pos {
    pub line: usize,
    /// Byte offset into the line, always on a `char` boundary.
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

impl PartialOrd for Pos {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pos {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.line, self.col).cmp(&(other.line, other.col))
    }
}

/// The selection: `anchor` stays put while `head` (the caret) moves with shift held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    /// An empty selection: just a caret.
    pub const fn caret(pos: Pos) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The selected range, start first.
    pub fn range(&self) -> (Pos, Pos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

/// The terminator after a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

/// One step of indentation, guessed from the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    Tab,
    Spaces(usize),
}

impl Indent {
    fn text(self) -> String {
        match self {
            Indent::Tab => "\t".to_owned(),
            Indent::Spaces(n) => " ".repeat(n),
        }
    }
}

/// The file isn't UTF-8 text, so it can't be edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotText;

impl fmt::Display for NotText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the file is not UTF-8 text")
    }
}

impl std::error::Error for NotText {}

/// One replacement: the text `old` at `start` became `new`.
#[derive(Debug, Clone)]
struct Edit {
    start: Pos,
    old: String,
    new: String,
}

/// What a group of undoable edits is, so typing merges into one undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Typing,
    DeleteBack,
    DeleteForward,
}

/// A range of lines that an edit replaced, so a view can shift the diff marks and ghost
/// rows it keeps alongside the text (ADR 0026). Lines `first..first + removed` became
/// `first..first + inserted`. Recorded for every edit, undo and redo; drained by
/// [`TextBuffer::take_line_changes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineChange {
    /// The first line the edit touched.
    pub first: usize,
    /// How many lines were there before.
    pub removed: usize,
    /// How many are there now.
    pub inserted: usize,
}

/// Edits undone and redone together, with the selection before and after.
#[derive(Debug, Clone)]
struct Transaction {
    id: u64,
    edits: Vec<Edit>,
    before: Selection,
    after: Selection,
}

/// An editable text buffer. See the module docs.
#[derive(Debug, Clone)]
pub struct TextBuffer {
    /// Never empty.
    lines: Vec<String>,
    /// The terminator after each line but the last: `endings.len() == lines.len() - 1`.
    endings: Vec<LineEnding>,
    bom: bool,
    /// Used for new lines: the file's most common terminator.
    ending: LineEnding,
    indent: Indent,
    selection: Selection,
    /// The column, in chars, that up/down moves aim for.
    goal_col: Option<usize>,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    /// The kind of the open undo group, if the last transaction may still grow.
    group: Option<Group>,
    next_id: u64,
    /// The id of the transaction on top of the undo stack when last saved (0: none).
    saved_id: u64,
    revision: u64,
    /// The text the last `replace_raw` removed, picked up by `record`.
    removed: String,
    /// Line edits since the view last drained them (see [`LineChange`]).
    line_changes: Vec<LineChange>,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextBuffer {
    /// A buffer holding `text`, with `\n` or `\r\n` line endings kept as they are.
    pub fn new(text: &str) -> Self {
        let (bom, text) = match text.strip_prefix(BOM) {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let mut lines = Vec::new();
        let mut endings = Vec::new();
        split_lines(text, &mut lines, &mut endings);
        let crlf = endings.iter().filter(|e| **e == LineEnding::CrLf).count();
        let ending = if crlf * 2 > endings.len() {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        };
        let indent = guess_indent(&lines);
        Self {
            lines,
            endings,
            bom,
            ending,
            indent,
            selection: Selection::default(),
            goal_col: None,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            next_id: 1,
            saved_id: 0,
            revision: 0,
            removed: String::new(),
            line_changes: Vec::new(),
        }
    }

    /// A buffer from a file's bytes; fails if they aren't UTF-8.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, NotText> {
        std::str::from_utf8(bytes)
            .map(Self::new)
            .map_err(|_| NotText)
    }

    /// The file's bytes: the same as were read if nothing was edited.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = String::with_capacity(self.len_bytes() + if self.bom { 3 } else { 0 });
        if self.bom {
            out.push_str(BOM);
        }
        for (i, line) in self.lines.iter().enumerate() {
            out.push_str(line);
            if let Some(ending) = self.endings.get(i) {
                out.push_str(ending.as_str());
            }
        }
        out.into_bytes()
    }

    fn len_bytes(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>()
            + self.endings.iter().map(|e| e.as_str().len()).sum::<usize>()
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// A line's text without its terminator. Panics past the last line.
    pub fn line(&self, line: usize) -> &str {
        &self.lines[line]
    }

    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(String::as_str)
    }

    pub fn has_bom(&self) -> bool {
        self.bom
    }

    /// The terminator new lines get.
    pub fn line_ending(&self) -> LineEnding {
        self.ending
    }

    pub fn indent(&self) -> Indent {
        self.indent
    }

    /// Goes up with every change, undo and redo, so views can cache by it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Take the line edits since this was last called, oldest first (see [`LineChange`]).
    /// A view applies them in order to the diff marks and ghost rows it keeps alongside the
    /// text, so those shift with edits until step 5 diffs the text properly.
    pub fn take_line_changes(&mut self) -> Vec<LineChange> {
        std::mem::take(&mut self.line_changes)
    }

    /// True when the text differs from the last save (or the load).
    pub fn is_modified(&self) -> bool {
        self.top_id() != self.saved_id
    }

    /// Call after writing [`to_bytes`](Self::to_bytes) to disk.
    pub fn mark_saved(&mut self) {
        self.saved_id = self.top_id();
        self.group = None;
    }

    /// Where the history stands, for a save that writes in the background: give it to
    /// [`mark_saved_at`](Self::mark_saved_at) once the write is done. Ends the open typing
    /// step, so text typed during the write is a step of its own and stays unsaved.
    pub fn save_point(&mut self) -> u64 {
        self.group = None;
        self.top_id()
    }

    /// The text as it was at `point` (from [`save_point`](Self::save_point)) is on disk.
    pub fn mark_saved_at(&mut self, point: u64) {
        self.saved_id = point;
    }

    fn top_id(&self) -> u64 {
        self.undo.last().map_or(0, |t| t.id)
    }

    // ---- positions -------------------------------------------------------------------

    /// The end of the text.
    pub fn end(&self) -> Pos {
        let line = self.lines.len() - 1;
        Pos::new(line, self.lines[line].len())
    }

    /// The nearest valid position: inside the text and on a `char` boundary.
    pub fn clip(&self, pos: Pos) -> Pos {
        if pos.line >= self.lines.len() {
            return self.end();
        }
        let text = &self.lines[pos.line];
        let mut col = pos.col.min(text.len());
        while !text.is_char_boundary(col) {
            col -= 1;
        }
        Pos::new(pos.line, col)
    }

    /// The text between two positions, with the file's own line endings.
    pub fn text_range(&self, start: Pos, end: Pos) -> String {
        let (start, end) = (self.clip(start), self.clip(end));
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        if start.line == end.line {
            return self.lines[start.line][start.col..end.col].to_owned();
        }
        let mut out = self.lines[start.line][start.col..].to_owned();
        for line in start.line..end.line {
            out.push_str(self.endings[line].as_str());
            if line + 1 == end.line {
                out.push_str(&self.lines[end.line][..end.col]);
            } else {
                out.push_str(&self.lines[line + 1]);
            }
        }
        out
    }

    // ---- UTF-16 offsets ------------------------------------------------------------------
    //
    // GPUI's input handler addresses the text as UTF-16 code-unit offsets. The logical text
    // it counts is the lines joined by a single `\n` (one unit per line break), whatever the
    // file's real endings are; the buffer keeps the real endings for writing back. These walk
    // the lines, which is fine up to tens of thousands of lines; add a per-line prefix sum if
    // a profile ever says otherwise.

    /// The whole text's length in UTF-16 code units.
    pub fn len_utf16(&self) -> usize {
        let chars: usize = self.lines.iter().map(|l| utf16_len(l)).sum();
        chars + self.lines.len().saturating_sub(1)
    }

    /// A position as a UTF-16 offset into the logical text.
    pub fn pos_to_offset(&self, pos: Pos) -> usize {
        let pos = self.clip(pos);
        let before: usize = self.lines[..pos.line]
            .iter()
            .map(|l| utf16_len(l) + 1)
            .sum();
        before + utf16_len(&self.lines[pos.line][..pos.col])
    }

    /// A UTF-16 offset back to a position, clamped to the end of the text.
    pub fn offset_to_pos(&self, offset: usize) -> Pos {
        let mut acc = 0;
        for (i, line) in self.lines.iter().enumerate() {
            let len = utf16_len(line);
            if offset <= acc + len {
                return Pos::new(i, byte_col_for_utf16(line, offset - acc));
            }
            acc += len + 1; // the line's units and the `\n` after it
        }
        self.end()
    }

    /// The position after `text` if it were inserted at `start`.
    fn end_of(start: Pos, text: &str) -> Pos {
        match text.rfind('\n') {
            None => Pos::new(start.line, start.col + text.len()),
            Some(i) => Pos::new(start.line + text.matches('\n').count(), text.len() - i - 1),
        }
    }

    // ---- selection and moves ------------------------------------------------------------

    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// The caret: the selection's head.
    pub fn caret(&self) -> Pos {
        self.selection.head
    }

    /// Set the selection (clipped). Ends the current undo group.
    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = Selection {
            anchor: self.clip(selection.anchor),
            head: self.clip(selection.head),
        };
        self.goal_col = None;
        self.group = None;
    }

    /// Move the caret to `pos`; with `extend` the anchor stays, as with shift held.
    pub fn move_to(&mut self, pos: Pos, extend: bool) {
        let head = self.clip(pos);
        let anchor = if extend { self.selection.anchor } else { head };
        self.set_selection(Selection { anchor, head });
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection {
            anchor: Pos::default(),
            head: self.end(),
        });
    }

    /// The selected text with `\n` line endings, for the clipboard.
    pub fn selected_text(&self) -> String {
        let (start, end) = self.selection.range();
        self.text_range(start, end).replace("\r\n", "\n")
    }

    /// One char left. Without `extend`, a selection collapses to its start.
    pub fn move_left(&mut self, extend: bool) {
        if !extend && !self.selection.is_empty() {
            let (start, _) = self.selection.range();
            return self.move_to(start, false);
        }
        let pos = self.prev_char(self.caret());
        self.move_to(pos, extend);
    }

    /// One char right. Without `extend`, a selection collapses to its end.
    pub fn move_right(&mut self, extend: bool) {
        if !extend && !self.selection.is_empty() {
            let (_, end) = self.selection.range();
            return self.move_to(end, false);
        }
        let pos = self.next_char(self.caret());
        self.move_to(pos, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let pos = self.prev_word(self.caret());
        self.move_to(pos, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let pos = self.next_word(self.caret());
        self.move_to(pos, extend);
    }

    /// Up `n` lines, aiming for the column the caret started from.
    pub fn move_up(&mut self, n: usize, extend: bool) {
        let caret = self.caret();
        if caret.line == 0 {
            return self.move_to(Pos::new(0, 0), extend);
        }
        self.move_vertically(caret.line.saturating_sub(n), extend);
    }

    /// Down `n` lines, aiming for the column the caret started from.
    pub fn move_down(&mut self, n: usize, extend: bool) {
        let caret = self.caret();
        let last = self.lines.len() - 1;
        if caret.line == last {
            return self.move_to(self.end(), extend);
        }
        self.move_vertically((caret.line + n).min(last), extend);
    }

    fn move_vertically(&mut self, line: usize, extend: bool) {
        let caret = self.caret();
        let goal = self
            .goal_col
            .unwrap_or_else(|| self.lines[caret.line][..caret.col].chars().count());
        let col = byte_of_char(&self.lines[line], goal);
        self.move_to(Pos::new(line, col), extend);
        self.goal_col = Some(goal);
    }

    /// Home: to the first non-blank char, or to column 0 if already there.
    pub fn move_line_start(&mut self, extend: bool) {
        let caret = self.caret();
        let first = first_non_blank(&self.lines[caret.line]);
        let col = if caret.col == first { 0 } else { first };
        self.move_to(Pos::new(caret.line, col), extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let line = self.caret().line;
        self.move_to(Pos::new(line, self.lines[line].len()), extend);
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.move_to(Pos::default(), extend);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.move_to(self.end(), extend);
    }

    /// Select the word (or run of blanks or punctuation) around `pos`, as a double click.
    pub fn select_word_at(&mut self, pos: Pos) {
        let pos = self.clip(pos);
        let text = &self.lines[pos.line];
        let class = text[pos.col..]
            .chars()
            .next()
            .or_else(|| text[..pos.col].chars().next_back())
            .map(CharClass::of);
        let Some(class) = class else {
            return self.move_to(pos, false);
        };
        let start = text[..pos.col]
            .char_indices()
            .rev()
            .take_while(|(_, c)| CharClass::of(*c) == class)
            .last()
            .map_or(pos.col, |(i, _)| i);
        let end = text[pos.col..]
            .char_indices()
            .find(|(_, c)| CharClass::of(*c) != class)
            .map_or(text.len(), |(i, _)| pos.col + i);
        self.set_selection(Selection {
            anchor: Pos::new(pos.line, start),
            head: Pos::new(pos.line, end),
        });
    }

    /// Select whole lines, terminators included, as a triple click.
    pub fn select_line_at(&mut self, line: usize) {
        let line = line.min(self.lines.len() - 1);
        let head = if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            Pos::new(line, self.lines[line].len())
        };
        self.set_selection(Selection {
            anchor: Pos::new(line, 0),
            head,
        });
    }

    fn prev_char(&self, pos: Pos) -> Pos {
        if pos.col > 0 {
            let text = &self.lines[pos.line];
            let len = text[..pos.col]
                .chars()
                .next_back()
                .map_or(1, char::len_utf8);
            Pos::new(pos.line, pos.col - len)
        } else if pos.line > 0 {
            Pos::new(pos.line - 1, self.lines[pos.line - 1].len())
        } else {
            pos
        }
    }

    fn next_char(&self, pos: Pos) -> Pos {
        let text = &self.lines[pos.line];
        if pos.col < text.len() {
            let len = text[pos.col..].chars().next().map_or(1, char::len_utf8);
            Pos::new(pos.line, pos.col + len)
        } else if pos.line + 1 < self.lines.len() {
            Pos::new(pos.line + 1, 0)
        } else {
            pos
        }
    }

    /// The start of the previous word: blanks are skipped, then one run of a kind.
    fn prev_word(&self, pos: Pos) -> Pos {
        if pos.col == 0 {
            return self.prev_char(pos);
        }
        let text = &self.lines[pos.line][..pos.col];
        let mut chars = text.char_indices().rev().peekable();
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let Some(&(_, first)) = chars.peek() else {
            return Pos::new(pos.line, 0);
        };
        let class = CharClass::of(first);
        let mut col = pos.col;
        while let Some((i, _)) = chars.next_if(|(_, c)| CharClass::of(*c) == class) {
            col = i;
        }
        Pos::new(pos.line, col)
    }

    /// The end of the next word: blanks are skipped, then one run of a kind.
    fn next_word(&self, pos: Pos) -> Pos {
        let line = &self.lines[pos.line];
        if pos.col == line.len() {
            return self.next_char(pos);
        }
        let text = &line[pos.col..];
        let mut chars = text.char_indices().peekable();
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let Some(&(_, first)) = chars.peek() else {
            return Pos::new(pos.line, line.len());
        };
        let class = CharClass::of(first);
        while chars.next_if(|(_, c)| CharClass::of(*c) == class).is_some() {}
        let col = chars.peek().map_or(line.len(), |(i, _)| pos.col + i);
        Pos::new(pos.line, col)
    }

    // ---- editing -------------------------------------------------------------------------

    /// Replace the selection with `text` (typing or pasting). Its line endings become the
    /// file's own. Single typed characters merge into one undo step.
    pub fn insert(&mut self, text: &str) {
        let text = self.normalize_endings(text);
        let (start, end) = self.selection.range();
        let typing = start == end && text.chars().count() == 1 && text != "\n";
        let merge = typing && self.group == Some(Group::Typing) && !self.starts_word(start, &text);
        let edit_end = self.replace_raw(start, end, &text);
        let after = Selection::caret(edit_end);
        let group = typing.then_some(Group::Typing);
        self.record(start, text, after, group, merge);
    }

    /// Replace a range with `text` as one undo step and put the caret after it.
    pub fn replace(&mut self, start: Pos, end: Pos, text: &str) {
        self.set_selection(Selection {
            anchor: start,
            head: end,
        });
        let text = self.normalize_endings(text);
        let (start, end) = self.selection.range();
        let edit_end = self.replace_raw(start, end, &text);
        self.record(start, text, Selection::caret(edit_end), None, false);
    }

    /// Enter: a new line indented like the current one, one step deeper after `{`.
    /// Between `{` and `}` the brace goes to its own line.
    pub fn newline(&mut self) {
        let (start, _) = self.selection.range();
        let line = &self.lines[start.line];
        let lead: String = line[..start.col]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let before = line[..start.col].trim_end();
        let (_, end) = self.selection.range();
        let closes = end.line == start.line && line[end.col..].trim_start().starts_with('}');
        let nl = self.ending.as_str();
        if before.ends_with('{') {
            let inner = format!("{lead}{}", self.indent.text());
            if closes {
                self.insert_with_caret(&format!("{nl}{inner}{nl}{lead}"), nl.len() + inner.len());
            } else {
                self.insert_with_caret(&format!("{nl}{inner}"), nl.len() + inner.len());
            }
        } else {
            self.insert_with_caret(&format!("{nl}{lead}"), nl.len() + lead.len());
        }
    }

    /// Replace the selection with `text` (already in the file's line endings) and put the
    /// caret `caret` bytes into it. One undo step.
    fn insert_with_caret(&mut self, text: &str, caret: usize) {
        let (start, end) = self.selection.range();
        self.replace_raw(start, end, text);
        let after = Selection::caret(Self::end_of(start, &text[..caret].replace('\r', "")));
        self.record(start, text.to_owned(), after, None, false);
    }

    /// Tab: one indent step (spaces up to the next stop) at the caret.
    pub fn insert_tab(&mut self) {
        let text = match self.indent {
            Indent::Tab => "\t".to_owned(),
            Indent::Spaces(n) => {
                let (start, _) = self.selection.range();
                let col = self.lines[start.line][..start.col].chars().count();
                " ".repeat(n - col % n)
            }
        };
        let (start, end) = self.selection.range();
        let edit_end = self.replace_raw(start, end, &text);
        self.record(start, text, Selection::caret(edit_end), None, false);
    }

    /// The lines a line command works on: the selection's, minus a last line the selection
    /// only reaches at column 0 (it looks unselected).
    fn selected_lines(&self) -> std::ops::RangeInclusive<usize> {
        let (start, end) = self.selection.range();
        let last = if end.line > start.line && end.col == 0 {
            end.line - 1
        } else {
            end.line
        };
        start.line..=last
    }

    /// Change the start of each selected line as one undo step: `edit` gives, for a line,
    /// how many leading bytes to remove and what to insert there. The selection's ends move
    /// with their line's text.
    fn edit_line_starts(&mut self, edit: impl Fn(&str) -> Option<(usize, String)>) {
        self.edit_lines(|line| edit(line).map(|(remove, insert)| (0, remove, insert)));
    }

    /// Change each selected line in one place as one undo step: `edit` gives, for a line,
    /// the byte column, how many bytes to remove there and what to insert. The selection's
    /// ends move with their line's text.
    fn edit_lines(&mut self, edit: impl Fn(&str) -> Option<(usize, usize, String)>) {
        let mut selection = self.selection;
        let mut first = true;
        for line in self.selected_lines() {
            let Some((col, remove, insert)) = edit(&self.lines[line]) else {
                continue;
            };
            let start = Pos::new(line, col);
            self.replace_raw(start, Pos::new(line, col + remove), &insert);
            for pos in [&mut selection.anchor, &mut selection.head] {
                if pos.line == line && pos.col >= col {
                    // A position inside the removed part ends up after the inserted text.
                    pos.col = col + insert.len() + (pos.col - col).saturating_sub(remove);
                }
            }
            self.record(start, insert, selection, None, !first);
            first = false;
        }
        if !first {
            if let Some(t) = self.undo.last_mut() {
                t.after = selection;
            }
            self.selection = selection;
        }
    }

    /// Tab over several lines: one indent level more on each non-blank selected line.
    pub fn indent_lines(&mut self) {
        let unit = self.indent.text();
        self.edit_line_starts(|line| (!line.trim().is_empty()).then(|| (0, unit.clone())));
    }

    /// Shift-Tab: one indent level less on each selected line (a tab, or up to one level of
    /// spaces).
    pub fn outdent_lines(&mut self) {
        let width = match self.indent {
            Indent::Tab => 4,
            Indent::Spaces(n) => n,
        };
        self.edit_line_starts(|line| {
            let remove = if line.starts_with('\t') {
                1
            } else {
                line.bytes().take(width).take_while(|&b| b == b' ').count()
            };
            (remove > 0).then(|| (remove, String::new()))
        });
    }

    /// Duplicate the selected lines below themselves; the selection moves onto the copy.
    pub fn duplicate_lines(&mut self) {
        let lines = self.selected_lines();
        let (first, last) = (*lines.start(), *lines.end());
        let nl = self.ending.as_str();
        let text = format!("{nl}{}", self.lines[first..=last].join(nl));
        let at = Pos::new(last, self.lines[last].len());
        self.replace_raw(at, at, &text);
        let after = self.selection_moved(last - first + 1, true);
        self.record(at, text, after, None, false);
    }

    /// Move the selected lines one line up (`up`) or down, past their neighbour. Nothing
    /// happens at the start or end of the file.
    pub fn move_lines(&mut self, up: bool) {
        let lines = self.selected_lines();
        let (first, last) = (*lines.start(), *lines.end());
        if (up && first == 0) || (!up && last + 1 >= self.lines.len()) {
            return;
        }
        let nl = self.ending.as_str();
        let block = self.lines[first..=last].join(nl);
        let (from, to, text) = if up {
            let above = &self.lines[first - 1];
            (first - 1, last, format!("{block}{nl}{above}"))
        } else {
            let below = &self.lines[last + 1];
            (first, last + 1, format!("{below}{nl}{block}"))
        };
        let start = Pos::new(from, 0);
        let end = Pos::new(to, self.lines[to].len());
        let after = self.selection_moved(1, !up);
        self.replace_raw(start, end, &text);
        self.record(start, text, after, None, false);
    }

    /// The selection moved `lines` lines down (`down`) or up.
    fn selection_moved(&self, lines: usize, down: bool) -> Selection {
        let shift = |p: Pos| Pos::new(if down { p.line + lines } else { p.line - lines }, p.col);
        Selection {
            anchor: shift(self.selection.anchor),
            head: shift(self.selection.head),
        }
    }

    /// Comment the selected lines out with `prefix` (`//`, `#`) followed by a space, at the
    /// smallest indent among them; when every non-blank one is already commented, take the
    /// comments away instead. Blank lines are left alone. One undo step.
    pub fn toggle_comment(&mut self, prefix: &str) {
        let lines = self.selected_lines();
        let content: Vec<(usize, &str)> = lines
            .map(|i| {
                let line = self.lines[i].as_str();
                let indent = line.len() - line.trim_start().len();
                (indent, &line[indent..])
            })
            .filter(|(_, rest)| !rest.is_empty())
            .collect();
        if content.is_empty() {
            return;
        }
        let commented = content.iter().all(|(_, rest)| rest.starts_with(prefix));
        let column = content.iter().map(|(indent, _)| *indent).min().unwrap_or(0);
        let prefix = prefix.to_owned();
        if commented {
            self.edit_lines(|line| {
                let indent = line.len() - line.trim_start().len();
                let rest = &line[indent..];
                let after = &rest[prefix.len().min(rest.len())..];
                let space = usize::from(after.starts_with(' '));
                rest.starts_with(&prefix)
                    .then(|| (indent, prefix.len() + space, String::new()))
            });
        } else {
            self.edit_lines(|line| {
                (!line.trim().is_empty()).then(|| (column, 0, format!("{prefix} ")))
            });
        }
    }

    /// Backspace: the selection, else one char; in leading spaces, back to the previous
    /// indent stop.
    pub fn backspace(&mut self) {
        if !self.selection.is_empty() {
            return self.delete_selection();
        }
        let caret = self.caret();
        let mut start = self.prev_char(caret);
        if let Indent::Spaces(n) = self.indent {
            let before = &self.lines[caret.line][..caret.col];
            if caret.col > 0 && before.bytes().all(|b| b == b' ') {
                let stop = (caret.col - 1) / n * n;
                start = Pos::new(caret.line, stop);
            }
        }
        self.delete_range(start, caret, Group::DeleteBack);
    }

    /// Delete: the selection, else the next char.
    pub fn delete(&mut self) {
        if !self.selection.is_empty() {
            return self.delete_selection();
        }
        let caret = self.caret();
        let end = self.next_char(caret);
        self.delete_range(caret, end, Group::DeleteForward);
    }

    /// Ctrl-Backspace: the selection, else back to the previous word start.
    pub fn delete_word_back(&mut self) {
        if !self.selection.is_empty() {
            return self.delete_selection();
        }
        let caret = self.caret();
        let start = self.prev_word(caret);
        self.delete_range(start, caret, Group::DeleteBack);
    }

    /// Ctrl-Delete: the selection, else up to the next word end.
    pub fn delete_word_forward(&mut self) {
        if !self.selection.is_empty() {
            return self.delete_selection();
        }
        let caret = self.caret();
        let end = self.next_word(caret);
        self.delete_range(caret, end, Group::DeleteForward);
    }

    fn delete_selection(&mut self) {
        let (start, end) = self.selection.range();
        self.replace_raw(start, end, "");
        self.record(start, String::new(), Selection::caret(start), None, false);
    }

    fn delete_range(&mut self, start: Pos, end: Pos, group: Group) {
        if start == end {
            return;
        }
        let merge = self.group == Some(group);
        self.replace_raw(start, end, "");
        self.record(
            start,
            String::new(),
            Selection::caret(start),
            Some(group),
            merge,
        );
    }

    /// True if typing `text` at `pos` starts a new word after a blank, which ends the
    /// typing undo step: undo then takes back a word at a time.
    fn starts_word(&self, pos: Pos, text: &str) -> bool {
        let prev = self.lines[pos.line][..pos.col].chars().next_back();
        let next = text.chars().next();
        matches!((prev, next), (Some(p), Some(n)) if p.is_whitespace() && !n.is_whitespace())
    }

    /// `\r\n`, lone `\r` and `\n` all become the file's line ending.
    fn normalize_endings(&self, text: &str) -> String {
        if !text.contains('\r') && (self.ending == LineEnding::Lf || !text.contains('\n')) {
            return text.to_owned();
        }
        let unix = text.replace("\r\n", "\n").replace('\r', "\n");
        match self.ending {
            LineEnding::Lf => unix,
            LineEnding::CrLf => unix.replace('\n', "\r\n"),
        }
    }

    /// Push the edit `replace_raw` just made at `start` onto the undo stack, or grow the
    /// open transaction when `merge`.
    fn record(
        &mut self,
        start: Pos,
        new: String,
        after: Selection,
        group: Option<Group>,
        merge: bool,
    ) {
        let old = std::mem::take(&mut self.removed);
        let edit = Edit { start, old, new };
        let before = self.selection;
        self.redo.clear();
        match self.undo.last_mut() {
            Some(t) if merge && t.id != self.saved_id => {
                t.edits.push(edit);
                t.after = after;
            }
            _ => {
                let id = self.next_id;
                self.next_id += 1;
                self.undo.push(Transaction {
                    id,
                    edits: vec![edit],
                    before,
                    after,
                });
            }
        }
        self.selection = after;
        self.goal_col = None;
        self.group = group;
        self.revision += 1;
    }

    // ---- undo ----------------------------------------------------------------------------

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Take back the last step and restore the selection before it.
    pub fn undo(&mut self) -> bool {
        let Some(t) = self.undo.pop() else {
            return false;
        };
        for edit in t.edits.iter().rev() {
            let end = Self::end_of(edit.start, &edit.new);
            self.replace_raw(edit.start, end, &edit.old);
        }
        self.selection = t.before;
        self.finish_history_step();
        self.redo.push(t);
        true
    }

    /// Do again what was undone and restore the selection after it.
    pub fn redo(&mut self) -> bool {
        let Some(t) = self.redo.pop() else {
            return false;
        };
        for edit in &t.edits {
            let end = Self::end_of(edit.start, &edit.old);
            self.replace_raw(edit.start, end, &edit.new);
        }
        self.selection = t.after;
        self.finish_history_step();
        self.undo.push(t);
        true
    }

    fn finish_history_step(&mut self) {
        self.goal_col = None;
        self.group = None;
        self.revision += 1;
    }

    // ---- find ----------------------------------------------------------------------------

    /// Every match of `query` (which may not span lines), in order.
    pub fn find_all(&self, query: &str, case_sensitive: bool) -> Vec<(Pos, Pos)> {
        let mut out = Vec::new();
        if query.is_empty() || query.contains('\n') {
            return out;
        }
        for (line, text) in self.lines.iter().enumerate() {
            let mut from = 0;
            while let Some((s, e)) = find_in(text, query, from, case_sensitive) {
                out.push((Pos::new(line, s), Pos::new(line, e)));
                from = e;
            }
        }
        out
    }

    /// The first match at or after `from`, wrapping round to the start.
    pub fn find_next(&self, query: &str, from: Pos, case_sensitive: bool) -> Option<(Pos, Pos)> {
        let all = self.find_all(query, case_sensitive);
        all.iter()
            .find(|(s, _)| *s >= from)
            .or_else(|| all.first())
            .copied()
    }

    /// The last match that starts before `from`, wrapping round to the end.
    pub fn find_prev(&self, query: &str, from: Pos, case_sensitive: bool) -> Option<(Pos, Pos)> {
        let all = self.find_all(query, case_sensitive);
        all.iter()
            .rev()
            .find(|(s, _)| *s < from)
            .or_else(|| all.last())
            .copied()
    }

    // ---- the one primitive that changes text ---------------------------------------------

    /// Replace `start..end` with `text`, whose `\n` and `\r\n` are kept as written. Returns
    /// the end of the inserted text; the removed text is left for [`record`](Self::record).
    fn replace_raw(&mut self, start: Pos, end: Pos, text: &str) -> Pos {
        let removed = self.text_range(start, end);
        let prefix = &self.lines[start.line][..start.col];
        let suffix = &self.lines[end.line][end.col..];
        let mut lines = Vec::new();
        let mut endings = Vec::new();
        split_lines(&format!("{prefix}{text}{suffix}"), &mut lines, &mut endings);
        self.line_changes.push(LineChange {
            first: start.line,
            removed: end.line - start.line + 1,
            inserted: lines.len(),
        });
        self.lines.splice(start.line..=end.line, lines);
        self.endings.splice(start.line..end.line, endings);
        self.removed = removed;
        Self::end_of(start, &text.replace('\r', ""))
    }
}

/// UTF-16 code units in `s`.
fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// The byte offset in `line` at UTF-16 unit `target`, on a `char` boundary. An offset that
/// falls inside a surrogate pair snaps to the start of that character.
fn byte_col_for_utf16(line: &str, target: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in line.char_indices() {
        if units >= target {
            return byte;
        }
        units += ch.len_utf16();
        if units > target {
            return byte;
        }
    }
    line.len()
}

/// `line` with each tab expanded to spaces up to the next multiple of `tab_width`, so the
/// app can shape and measure a monospace row. Pure; the editor shapes the result.
pub fn expand_tabs(line: &str, tab_width: usize) -> String {
    let tab = tab_width.max(1);
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for ch in line.chars() {
        if ch == '\t' {
            let n = tab - col % tab;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

/// The visual column (character cells) at byte offset `byte_col` of `line`: a tab advances
/// to the next multiple of `tab_width`, every other character is one cell. `byte_col` must
/// be on a `char` boundary.
pub fn visual_column(line: &str, byte_col: usize, tab_width: usize) -> usize {
    let tab = tab_width.max(1);
    let mut col = 0;
    for (byte, ch) in line.char_indices() {
        if byte >= byte_col {
            break;
        }
        col = if ch == '\t' {
            (col / tab + 1) * tab
        } else {
            col + 1
        };
    }
    col
}

/// The byte offset in `line`, on a `char` boundary, whose visual column is nearest
/// `visual_col` — the inverse of [`visual_column`], snapping to the closer side of a tab.
pub fn byte_column(line: &str, visual_col: usize, tab_width: usize) -> usize {
    let tab = tab_width.max(1);
    let mut col = 0;
    for (byte, ch) in line.char_indices() {
        if col >= visual_col {
            return byte;
        }
        let next = if ch == '\t' {
            (col / tab + 1) * tab
        } else {
            col + 1
        };
        if next > visual_col {
            let (before, after) = (visual_col - col, next - visual_col);
            return if after < before {
                byte + ch.len_utf8()
            } else {
                byte
            };
        }
        col = next;
    }
    line.len()
}

/// Split text into lines and the terminators between them; always at least one line.
fn split_lines(text: &str, lines: &mut Vec<String>, endings: &mut Vec<LineEnding>) {
    let mut rest = text;
    while let Some(i) = rest.find('\n') {
        let (line, ending) = match rest[..i].strip_suffix('\r') {
            Some(line) => (line, LineEnding::CrLf),
            None => (&rest[..i], LineEnding::Lf),
        };
        lines.push(line.to_owned());
        endings.push(ending);
        rest = &rest[i + 1..];
    }
    lines.push(rest.to_owned());
}

/// Tabs if more lines start with a tab than with spaces, else 2 or 4 spaces.
fn guess_indent(lines: &[String]) -> Indent {
    let tabs = lines.iter().filter(|l| l.starts_with('\t')).count();
    let spaced: Vec<usize> = lines
        .iter()
        .filter(|l| l.starts_with(' ') && !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .collect();
    if tabs > spaced.len() {
        return Indent::Tab;
    }
    let mut votes = [0usize; 3];
    for width in &spaced {
        for (i, step) in [8, 4, 2].iter().enumerate() {
            if width % step == 0 {
                votes[i] += 1;
                break;
            }
        }
    }
    // 2 only when most indents aren't multiples of 4; aligned continuation lines in a
    // 4-space file mustn't flip it.
    if votes[2] * 2 > spaced.len() {
        Indent::Spaces(2)
    } else {
        Indent::Spaces(4)
    }
}

/// The byte offset of the `n`th char, or the line's end.
fn byte_of_char(text: &str, n: usize) -> usize {
    text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
}

fn first_non_blank(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

/// The first match of `query` in `text` at or after byte `from`.
/// The line comment for a file, by its extension: `//` for C-like languages, `#` for
/// scripts and config. `None` when unknown.
pub fn line_comment_for(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "cs" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "rs" | "java" | "kt" | "go" | "c" | "h"
        | "cpp" | "hpp" | "swift" | "scss" | "fs" => "//",
        "sh" | "bash" | "ps1" | "psm1" | "py" | "rb" | "yml" | "yaml" | "toml" | "r" => "#",
        _ => return None,
    })
}

/// Smart case for find: the case only matters when the query has a capital letter.
pub fn smart_case(query: &str) -> bool {
    query.chars().any(char::is_uppercase)
}

fn find_in(text: &str, query: &str, from: usize, case_sensitive: bool) -> Option<(usize, usize)> {
    if case_sensitive {
        return text[from..]
            .find(query)
            .map(|i| (from + i, from + i + query.len()));
    }
    let query: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    text[from..].char_indices().find_map(|(i, _)| {
        let start = from + i;
        let mut want = query.iter();
        for (j, c) in text[start..].char_indices() {
            if !c.to_lowercase().all(|l| want.next() == Some(&l)) {
                return None;
            }
            if want.len() == 0 {
                return Some((start, start + j + c.len_utf8()));
            }
        }
        None
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Blank,
    Word,
    Punct,
}

impl CharClass {
    fn of(c: char) -> Self {
        if c.is_whitespace() {
            CharClass::Blank
        } else if c.is_alphanumeric() || c == '_' {
            CharClass::Word
        } else {
            CharClass::Punct
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(text: &str) -> TextBuffer {
        TextBuffer::new(text)
    }

    impl TextBuffer {
        /// The whole text, for assertions.
        fn text(&self) -> String {
            String::from_utf8(self.to_bytes()).unwrap()
        }
    }

    fn text(b: &TextBuffer) -> String {
        String::from_utf8(b.to_bytes()).expect("utf-8")
    }

    fn at(b: &mut TextBuffer, line: usize, col: usize) {
        b.move_to(Pos::new(line, col), false);
    }

    #[test]
    fn round_trips_bytes_exactly() {
        for t in [
            "",
            "a",
            "a\n",
            "a\r\nb\r\n",
            "a\r\nb\nc",
            "\u{feff}using X;\r\n",
            "\tindent\n  é ✓ 漢字\n",
            "lone\rcr\n",
            "\n\n\n",
        ] {
            let b = TextBuffer::from_bytes(t.as_bytes()).expect("text");
            assert_eq!(b.to_bytes(), t.as_bytes(), "{t:?}");
        }
    }

    #[test]
    fn rejects_non_utf8() {
        assert_eq!(
            TextBuffer::from_bytes(&[0xff, 0xfe, 0x00]).err(),
            Some(NotText)
        );
    }

    #[test]
    fn final_newline_is_an_empty_last_line() {
        let b = buf("a\nb\n");
        assert_eq!(b.line_count(), 3);
        assert_eq!(b.line(2), "");
    }

    #[test]
    fn detects_line_ending_bom_and_indent() {
        let b = buf("\u{feff}class A\r\n{\r\n    int x;\r\n}\n");
        assert!(b.has_bom());
        assert_eq!(b.line_ending(), LineEnding::CrLf);
        assert_eq!(b.indent(), Indent::Spaces(4));
        assert_eq!(buf("a\n\tb\n\tc\n").indent(), Indent::Tab);
        assert_eq!(buf("a\n  b\n    c\n  d\n").indent(), Indent::Spaces(2));
        assert_eq!(
            buf("a\n    b\n    c\n      d\n").indent(),
            Indent::Spaces(4)
        );
        assert_eq!(buf("a\n    b\n        c\n").indent(), Indent::Spaces(4));
    }

    #[test]
    fn typing_uses_the_files_line_ending() {
        let mut b = buf("a\r\nb");
        at(&mut b, 0, 1);
        b.insert("x\ny\r\nz");
        assert_eq!(text(&b), "ax\r\ny\r\nz\r\nb");
        assert_eq!(b.caret(), Pos::new(2, 1));
    }

    #[test]
    fn insert_replaces_the_selection() {
        let mut b = buf("hello world");
        b.set_selection(Selection {
            anchor: Pos::new(0, 11),
            head: Pos::new(0, 6),
        });
        b.insert("there");
        assert_eq!(text(&b), "hello there");
        assert_eq!(b.caret(), Pos::new(0, 11));
    }

    #[test]
    fn clip_keeps_positions_on_char_boundaries() {
        let b = buf("é\nab");
        assert_eq!(b.clip(Pos::new(0, 1)), Pos::new(0, 0));
        assert_eq!(b.clip(Pos::new(1, 9)), Pos::new(1, 2));
        assert_eq!(b.clip(Pos::new(7, 0)), Pos::new(1, 2));
    }

    #[test]
    fn left_and_right_cross_lines_and_multibyte_chars() {
        let mut b = buf("aé\nb");
        at(&mut b, 0, 1);
        b.move_right(false);
        assert_eq!(b.caret(), Pos::new(0, 3));
        b.move_right(false);
        assert_eq!(b.caret(), Pos::new(1, 0));
        b.move_left(false);
        b.move_left(false);
        assert_eq!(b.caret(), Pos::new(0, 1));
    }

    #[test]
    fn left_collapses_a_selection_to_its_start() {
        let mut b = buf("abcdef");
        at(&mut b, 0, 1);
        b.move_to(Pos::new(0, 4), true);
        b.move_left(false);
        assert_eq!(b.selection(), Selection::caret(Pos::new(0, 1)));
    }

    #[test]
    fn word_moves() {
        let mut b = buf("    foo.Bar(x_1, y);");
        b.move_word_right(false);
        assert_eq!(b.caret().col, 7); // after foo
        b.move_word_right(false);
        assert_eq!(b.caret().col, 8); // after .
        b.move_word_right(false);
        assert_eq!(b.caret().col, 11); // after Bar
        b.move_line_end(false);
        b.move_word_left(false);
        assert_eq!(b.caret().col, 18); // before );
        b.move_word_left(false);
        assert_eq!(b.caret().col, 17); // before y
    }

    #[test]
    fn word_moves_cross_lines() {
        let mut b = buf("ab\ncd");
        at(&mut b, 0, 2);
        b.move_word_right(false);
        assert_eq!(b.caret(), Pos::new(1, 0));
        b.move_word_left(false);
        assert_eq!(b.caret(), Pos::new(0, 2));
    }

    #[test]
    fn up_and_down_keep_the_goal_column() {
        let mut b = buf("abcdef\nab\nabcdef");
        at(&mut b, 0, 5);
        b.move_down(1, false);
        assert_eq!(b.caret(), Pos::new(1, 2));
        b.move_down(1, false);
        assert_eq!(b.caret(), Pos::new(2, 5));
        b.move_down(1, false);
        assert_eq!(b.caret(), Pos::new(2, 6));
        b.move_up(10, false);
        assert_eq!(b.caret(), Pos::new(0, 6));
    }

    #[test]
    fn home_toggles_between_indent_and_column_zero() {
        let mut b = buf("    x");
        at(&mut b, 0, 5);
        b.move_line_start(false);
        assert_eq!(b.caret().col, 4);
        b.move_line_start(false);
        assert_eq!(b.caret().col, 0);
        b.move_line_start(false);
        assert_eq!(b.caret().col, 4);
    }

    #[test]
    fn double_and_triple_click_selections() {
        let mut b = buf("let foo_bar = 1;\nnext");
        b.select_word_at(Pos::new(0, 6));
        assert_eq!(b.selected_text(), "foo_bar");
        b.select_line_at(0);
        assert_eq!(b.selected_text(), "let foo_bar = 1;\n");
        b.select_line_at(1);
        assert_eq!(b.selected_text(), "next");
    }

    #[test]
    fn selected_text_uses_lf() {
        let mut b = buf("a\r\nb");
        b.select_all();
        assert_eq!(b.selected_text(), "a\nb");
    }

    #[test]
    fn newline_keeps_the_indent() {
        let mut b = buf("    int x;");
        b.move_line_end(false);
        b.newline();
        assert_eq!(text(&b), "    int x;\n    ");
        assert_eq!(b.caret(), Pos::new(1, 4));
    }

    #[test]
    fn newline_after_brace_indents_and_splits_braces() {
        let mut b = buf("    {}");
        at(&mut b, 0, 5);
        b.newline();
        assert_eq!(text(&b), "    {\n        \n    }");
        assert_eq!(b.caret(), Pos::new(1, 8));

        let mut b = buf("if (x) {\r\n");
        at(&mut b, 0, 8);
        b.newline();
        assert_eq!(text(&b), "if (x) {\r\n    \r\n");
        assert_eq!(b.caret(), Pos::new(1, 4));
    }

    #[test]
    fn tab_goes_to_the_next_stop() {
        let mut b = buf("ab");
        at(&mut b, 0, 1);
        b.insert_tab();
        assert_eq!(text(&b), "a   b");
        let mut b = buf("\tx\n");
        b.insert_tab();
        assert_eq!(text(&b), "\t\tx\n");
    }

    #[test]
    fn backspace_in_leading_spaces_goes_to_the_previous_stop() {
        let mut b = buf("    a\n      x");
        at(&mut b, 1, 6);
        b.backspace();
        assert_eq!(text(&b), "    a\n    x");
        b.backspace();
        assert_eq!(text(&b), "    a\nx");
    }

    #[test]
    fn backspace_and_delete_join_lines() {
        let mut b = buf("ab\r\ncd");
        at(&mut b, 1, 0);
        b.backspace();
        assert_eq!(text(&b), "abcd");
        b.delete();
        assert_eq!(text(&b), "abd");
    }

    #[test]
    fn delete_words() {
        let mut b = buf("foo bar baz");
        at(&mut b, 0, 7);
        b.delete_word_back();
        assert_eq!(text(&b), "foo  baz");
        b.delete_word_forward();
        assert_eq!(text(&b), "foo ");
    }

    #[test]
    fn typing_undoes_a_word_at_a_time() {
        let mut b = buf("");
        for c in "hello world".chars() {
            b.insert(&c.to_string());
        }
        assert!(b.undo());
        assert_eq!(text(&b), "hello ");
        assert!(b.undo());
        assert_eq!(text(&b), "");
        assert!(!b.undo());
        assert!(b.redo());
        assert!(b.redo());
        assert_eq!(text(&b), "hello world");
        assert_eq!(b.caret(), Pos::new(0, 11));
    }

    #[test]
    fn moving_the_caret_ends_the_typing_step() {
        let mut b = buf("");
        b.insert("a");
        b.insert("b");
        b.move_left(false);
        b.insert("c");
        b.undo();
        assert_eq!(text(&b), "ab");
    }

    #[test]
    fn backspaces_merge_into_one_step() {
        let mut b = buf("abcdef");
        b.move_line_end(false);
        b.backspace();
        b.backspace();
        b.backspace();
        b.undo();
        assert_eq!(text(&b), "abcdef");
        assert_eq!(b.caret(), Pos::new(0, 6));
    }

    #[test]
    fn undo_restores_the_selection() {
        let mut b = buf("one two");
        b.select_word_at(Pos::new(0, 5));
        b.insert("2");
        b.undo();
        assert_eq!(b.selected_text(), "two");
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut b = buf("");
        b.insert("a");
        b.undo();
        b.insert("b");
        assert!(!b.redo());
    }

    #[test]
    fn modified_follows_undo_back_to_the_save() {
        let mut b = buf("x");
        assert!(!b.is_modified());
        b.insert("a");
        assert!(b.is_modified());
        b.mark_saved();
        assert!(!b.is_modified());
        b.insert("b"); // must not merge into the saved step
        assert!(b.is_modified());
        b.undo();
        assert!(!b.is_modified());
        b.undo();
        assert!(b.is_modified());
        b.redo();
        assert!(!b.is_modified());
    }

    #[test]
    fn revision_goes_up_on_every_change() {
        let mut b = buf("");
        let r = b.revision();
        b.insert("a");
        assert!(b.revision() > r);
        let r = b.revision();
        b.undo();
        assert!(b.revision() > r);
    }

    #[test]
    fn duplicate_and_move_lines_are_one_step_each() {
        let mut b = buf("a\nb\nc\nd");
        b.set_selection(Selection {
            anchor: Pos::new(1, 0),
            head: Pos::new(2, 1),
        });
        b.duplicate_lines();
        assert_eq!(b.text(), "a\nb\nc\nb\nc\nd");
        assert_eq!(b.selection().range(), (Pos::new(3, 0), Pos::new(4, 1)));
        assert!(b.undo());
        assert_eq!(b.text(), "a\nb\nc\nd");
        assert_eq!(b.selection().range(), (Pos::new(1, 0), Pos::new(2, 1)));

        b.move_lines(true);
        assert_eq!(b.text(), "b\nc\na\nd");
        assert_eq!(b.selection().range(), (Pos::new(0, 0), Pos::new(1, 1)));
        // At the top nothing moves and no step is recorded.
        b.move_lines(true);
        assert_eq!(b.text(), "b\nc\na\nd");
        b.move_lines(false);
        b.move_lines(false);
        assert_eq!(b.text(), "a\nd\nb\nc");
        assert_eq!(b.selection().range(), (Pos::new(2, 0), Pos::new(3, 1)));
        b.move_lines(false);
        assert!(b.undo());
        assert!(b.undo());
        assert!(b.undo());
        assert_eq!(b.text(), "a\nb\nc\nd");
        assert!(!b.undo());

        // Line endings are the file's.
        let mut b = buf("x\r\ny");
        b.duplicate_lines();
        assert_eq!(b.text(), "x\r\nx\r\ny");
    }

    #[test]
    fn toggle_comment_adds_and_removes_at_the_smallest_indent() {
        let mut b = buf("    if (a)\n\n        run();\n    // done");
        b.set_selection(Selection {
            anchor: Pos::new(0, 6),
            head: Pos::new(2, 4),
        });
        b.toggle_comment("//");
        assert_eq!(b.text(), "    // if (a)\n\n    //     run();\n    // done");
        // The selection's ends moved with their text.
        assert_eq!(b.selection().range(), (Pos::new(0, 9), Pos::new(2, 7)));
        b.toggle_comment("//");
        assert_eq!(b.text(), "    if (a)\n\n        run();\n    // done");
        assert!(b.undo());
        assert!(b.undo());
        assert_eq!(b.text(), "    if (a)\n\n        run();\n    // done");
        assert!(!b.undo());
        // A comment without the space comes off too.
        let mut b = buf("#x");
        b.toggle_comment("#");
        assert_eq!(b.text(), "x");
        assert_eq!(line_comment_for(std::path::Path::new("A.CS")), Some("//"));
        assert_eq!(line_comment_for(std::path::Path::new("run.ps1")), Some("#"));
        assert_eq!(line_comment_for(std::path::Path::new("notes.md")), None);
    }

    #[test]
    fn find_is_case_sensitive_only_with_a_capital() {
        assert!(!smart_case("order"));
        assert!(smart_case("Order"));
        assert!(smart_case("École"));
        assert!(!smart_case("42 =="));
    }

    #[test]
    fn find_with_and_without_case() {
        let b = buf("Foo foo\nFOO bar foo");
        assert_eq!(b.find_all("foo", true).len(), 2);
        assert_eq!(b.find_all("foo", false).len(), 4);
        assert_eq!(
            b.find_next("foo", Pos::new(0, 5), true),
            Some((Pos::new(1, 8), Pos::new(1, 11)))
        );
        assert_eq!(
            b.find_next("foo", Pos::new(1, 9), true),
            Some((Pos::new(0, 4), Pos::new(0, 7)))
        );
        assert_eq!(
            b.find_prev("foo", Pos::new(0, 4), true),
            Some((Pos::new(1, 8), Pos::new(1, 11)))
        );
        assert!(b.find_all("", true).is_empty());
        assert_eq!(buf("ÉCOLE école").find_all("école", false).len(), 2);
    }

    #[test]
    fn utf16_offsets_count_astral_chars_as_pairs() {
        // "😀" is one char, two UTF-16 units; "é" is one of each.
        let b = buf("a😀é\nb");
        assert_eq!(
            b.len_utf16(),
            4 /* a,😀×2,é */ + 1 /* \n */ + 1 /* b */
        );
        // Byte col 5 is after "a😀é" (1 + 4 + 2 bytes): UTF-16 offset 4.
        assert_eq!(b.pos_to_offset(Pos::new(0, 7)), 4);
        assert_eq!(b.offset_to_pos(4), Pos::new(0, 7));
        // Start of line 1 is just past the `\n`.
        assert_eq!(b.pos_to_offset(Pos::new(1, 0)), 5);
        assert_eq!(b.offset_to_pos(5), Pos::new(1, 0));
        // An offset inside the surrogate pair snaps to the char's start.
        assert_eq!(b.offset_to_pos(2), Pos::new(0, 1));
        // Past the end clamps.
        assert_eq!(b.offset_to_pos(999), b.end());
    }

    #[test]
    fn line_endings_count_as_one_utf16_unit() {
        // A CRLF file still counts one unit per line break in the logical text.
        let b = buf("ab\r\ncd");
        assert_eq!(b.len_utf16(), 5);
        assert_eq!(b.pos_to_offset(Pos::new(1, 0)), 3);
    }

    #[test]
    fn indent_and_outdent_move_whole_lines_as_one_step() {
        let start = "a\n    b\n\nc\n";
        let mut b = buf(start);
        // From inside "a" to the start of "c": "c" looks unselected and stays.
        b.set_selection(Selection {
            anchor: Pos::new(0, 1),
            head: Pos::new(3, 0),
        });
        b.indent_lines();
        assert_eq!(text(&b), "    a\n        b\n\nc\n");
        // The selection moved with the text.
        assert_eq!(b.selection().anchor, Pos::new(0, 5));
        assert_eq!(b.selection().head, Pos::new(3, 0));
        b.outdent_lines();
        b.outdent_lines();
        assert_eq!(text(&b), "a\nb\n\nc\n");
        // Each command is one undo step.
        b.undo();
        assert_eq!(text(&b), start);
        b.undo();
        b.undo();
        assert_eq!(text(&b), start);
        assert!(!b.is_modified());
        // A tab-indented line loses one tab; a caret in the removed part goes to the start.
        let mut t = buf("\t\tx\n");
        t.move_to(Pos::new(0, 1), false);
        t.outdent_lines();
        assert_eq!(text(&t), "\tx\n");
        assert_eq!(t.caret(), Pos::new(0, 0));
    }

    #[test]
    fn typing_during_a_background_save_stays_unsaved() {
        let mut b = buf("x\n");
        b.move_to(Pos::new(0, 1), false);
        b.insert("a");
        let point = b.save_point();
        let written = b.to_bytes();
        // More typing while the write runs: a new step, not merged into the saved one.
        b.insert("b");
        b.mark_saved_at(point);
        assert_eq!(written, b"xa\n");
        assert!(b.is_modified());
        b.undo();
        assert!(!b.is_modified());
        assert_eq!(text(&b), "xa\n");
    }

    #[test]
    fn tab_columns_map_both_ways() {
        // "\tx" with width 4: the tab fills column 0..4, x is at column 4.
        assert_eq!(expand_tabs("\tx", 4), "    x");
        assert_eq!(visual_column("\tx", 0, 4), 0);
        assert_eq!(visual_column("\tx", 1, 4), 4); // after the tab (1 byte)
        assert_eq!(visual_column("\tx", 2, 4), 5); // after x
        // Inverse, snapping to the nearer side of the tab.
        assert_eq!(byte_column("\tx", 0, 4), 0);
        assert_eq!(byte_column("\tx", 1, 4), 0); // nearer the tab's start
        assert_eq!(byte_column("\tx", 3, 4), 1); // nearer its end
        assert_eq!(byte_column("\tx", 4, 4), 1); // start of x
        assert_eq!(byte_column("\tx", 5, 4), 2); // after x
        // A tab mid-line goes to the next stop, not a fixed width.
        assert_eq!(visual_column("ab\tc", 3, 4), 4);
    }

    #[test]
    fn the_line_change_journal_drains_each_call() {
        let mut b = buf("one\ntwo\nthree");
        b.take_line_changes(); // nothing from construction
        b.set_selection(Selection::caret(Pos::new(0, 3)));
        b.insert("\nsplit"); // one line became two
        let changes = b.take_line_changes();
        assert_eq!(
            changes,
            vec![LineChange {
                first: 0,
                removed: 1,
                inserted: 2
            }]
        );
        // Draining leaves it empty.
        assert!(b.take_line_changes().is_empty());
    }

    /// A tiny deterministic generator, so the property test needs no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        fn text(&mut self) -> String {
            const PIECES: [&str; 10] = ["a", "b", " ", "\t", "é", "漢", "\n", "\r\n", "{", "}"];
            (0..self.below(6))
                .map(|_| PIECES[self.below(PIECES.len())])
                .collect()
        }

        fn pos(&mut self, b: &TextBuffer) -> Pos {
            let line = self.below(b.line_count());
            b.clip(Pos::new(line, self.below(b.line(line).len() + 1)))
        }
    }

    #[test]
    fn random_edits_then_undo_all_gives_the_original_bytes() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for round in 0..300 {
            let original: String = (0..rng.below(8)).map(|_| rng.text()).collect();
            let original = if round % 3 == 0 {
                format!("\u{feff}{original}")
            } else {
                original
            };
            let mut b = buf(&original);
            let mut states = vec![b.to_bytes()];
            let mut tracked_lines = b.line_count();
            for _ in 0..40 {
                let anchor = rng.pos(&b);
                let head = rng.pos(&b);
                b.set_selection(Selection { anchor, head });
                match rng.below(10) {
                    0 => b.newline(),
                    1 => b.backspace(),
                    2 => b.delete(),
                    3 => b.delete_word_back(),
                    4 => b.delete_word_forward(),
                    5 => b.insert_tab(),
                    6 => b.replace(anchor, head, &rng.text()),
                    _ => b.insert(&rng.text()),
                }
                states.push(b.to_bytes());
                assert_eq!(b.clip(b.caret()), b.caret());
                // The line-change journal reconstructs the line count exactly.
                for ch in b.take_line_changes() {
                    tracked_lines = tracked_lines - ch.removed + ch.inserted;
                }
                assert_eq!(tracked_lines, b.line_count());
                // Offsets and positions round-trip through the caret.
                let caret = b.caret();
                assert_eq!(b.offset_to_pos(b.pos_to_offset(caret)), caret);
            }
            assert_eq!(b.pos_to_offset(b.end()), b.len_utf16());
            let final_bytes = b.to_bytes();
            while b.undo() {}
            assert_eq!(b.to_bytes(), original.as_bytes(), "round {round}");
            assert!(!b.is_modified());
            while b.redo() {}
            assert_eq!(b.to_bytes(), final_bytes, "round {round}");
            assert!(states.contains(&final_bytes));
        }
    }
}
