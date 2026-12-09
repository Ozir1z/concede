# 0026. The Level 4 editor

- Status: accepted
- Date: 2026-12-04
- Supersedes: ADR 0009 (basic code mode). Builds on: ADR 0022 (step C), 0025 (solution tree).
- Plan: `plans/editor.md`.

## Context

The user wants to edit files where they read them: from the solution tree, the map or the
Changes list. ADR 0009's code mode was a stopgap: no selection, no undo, no IME, and it
rewrote line endings. GPUI ships no editor widget, and Zed's is GPL, so we write our own.

## Decision

1. **Typing starts on `Enter` or a click** in the code; `Esc` goes back to navigating, so
   `j`/`k`, `n`/`p` and `g` keep working there. Not a vim-style editor. While typing, the
   view reports its own key context, so letters never reach the map's shortcuts.
2. **Unsaved changes are kept per file** when you switch files or zoom out, marked in the tree
   (a hollow ring) and counted in the header and footer. Closing the window with unsaved files asks first.
   Nothing saves on its own.
3. **Saving changes only the working tree.** A human edit isn't recorded in the decision
   log yet (as in ADR 0009).
4. **No new dependencies** for now. `concede_core::text_buffer::TextBuffer` keeps the text as
   lines plus the terminator after each line, so a file is written back byte for byte:
   mixed `\n`/`\r\n`, BOM and a missing final newline all survive. New lines take the file's
   most common ending; pasted text is converted to it. `ropey` only if measurements ask for it.
5. **Positions are (line, byte column)** on `char` boundaries. The app converts to the UTF-16
   offsets GPUI's input handler speaks.
6. **Undo groups typing a word at a time**: single typed characters merge until a caret
   move, a blank followed by a new word, or a save. Backspaces and deletes merge the same way.
   "Modified" means the top of the undo stack is not the step that was saved, so undoing
   back to the save clears the dot.
7. **One primitive changes text** (`replace_raw`); every edit is recorded as (start, old,
   new), and undo/redo replay those. A test makes random edits on random files (CRLF, BOM,
   multi-byte), undoes everything and checks for the original bytes.

Known edge: a line whose own text ends in a lone `\r` just before a `\n` ending would read
back as `\r\n` on undo. Typing and pasting never produce one, since a lone `\r` becomes the
file's line ending.

Rust note: the buffer is a plain struct with no GPUI types, so it is unit-tested without a
window. The view will own it (`Entity<…>`) and borrow it mutably only inside event handlers,
which is how GPUI keeps a single writer without locks.

## Alternatives rejected

- **Always editing, with every shortcut on `ctrl`**: loses the keyboard navigation that
  defines the other levels.
- **A rope (`ropey`) now**: source files are small enough for a line vector; it adds a
  dependency before a measurement asks for it.
- **Normalising line endings on load**: simpler, but any save would rewrite the whole file
  in the diff.
- **Auto-save**: an agent may be editing the same file; saving stays deliberate.

## Built (2026-12-09, close-the-loop step 7b)

Six commits (`563f5ff`, `fd9fec8`, `4c2ffb4`, `41e9350`, `44aaf47`, `495d7a7`). Decisions made
while building:

- **Refresh never replaces unsaved edits.** A re-read of the file on screen keeps a modified
  buffer and only flags "changed on disk". A re-read of the same, unmodified text keeps the
  buffer itself, so undo history and caret survive our own save.
- **Text goes through GPUI's input handler** (`impl EntityInputHandler for ConcedeRoot`,
  registered during paint from a `canvas` over the code list), so IME composition and dead
  keys go the platform's way. Moving and deleting keys go through a key handler under the
  `ConcedeEditing` context. The geometry is monospace: x = visual column × cell width.
- **Commands** (`undo`, `redo`, `cut`, `copy`, `paste_text`, `select_all`, `save` in
  `keymap.conf`) are bound only in `ConcedeEditing`, except `save`, which also works after
  `Esc`. Cut and copy with nothing selected take the line. Tab over several lines indents
  them, shift-Tab outdents: one undo step each (`TextBuffer::indent_lines`/`outdent_lines`).
- **Safe save** (`concede_core::save_file`): the file's size and modified time from the read
  (`FileStamp`) are checked before writing and again just before the rename. The text goes
  to a temporary file next to the original, renamed over it. A changed file is refused with
  a footer note. Only a `ctrl-s` right after that refusal overwrites; the "changed on disk"
  footer alone doesn't count as seen (a first version did, and overwrote an agent's edit in
  the check). No changes, no write: open and save leaves the file byte-identical.
- **The write runs in the background.** `TextBuffer::save_point` ends the open typing step
  and returns the history id being written; `mark_saved_at` marks exactly that one saved, so
  text typed during the write stays unsaved.
- **Unsaved buffers are put aside** in the workspace (`Workspace::unsaved`) with the stamp
  they started from, and taken back when the file opens. Closing the window with unsaved
  files in any workspace asks: Save all, Discard, Cancel (native dialog). Save all closes
  only if every save succeeded.
- **`c` in the Stories view** now opens the decision's lines at Level 4, typing; Esc twice
  goes back to the inbox. ADR 0009's code mode is gone.
- Agent-run workspaces stay read-only.

Limits, for 7c or later: diff marks don't follow typing (hidden while modified); no syntax
colours, find, or line commands yet; pasting a copied line goes in at the caret, not above
the line; a drag doesn't scroll when it leaves the code; the stale check leaves a window of
microseconds between the second check and the rename. IME and dead keys are wired but only
the user can check them.
