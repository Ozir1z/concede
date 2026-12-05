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
2. **Unsaved changes are kept per file** when you switch files or zoom out, marked with a dot in
   the tree and counted in the footer. Closing the window with unsaved files asks first.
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
