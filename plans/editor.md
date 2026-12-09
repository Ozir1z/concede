# Plan: the editor at Level 4 (ADR 0022, step C)

Status: **accepted 2026-12-04 (ADR 0026), recommended answers. Step 1 done; step 2a done
(2026-12-07: UTF-16 offsets, tab column helpers, line-change journal in `TextBuffer`); step 2b
parked half-done on the local branch `wip/editor-2b`, parked 2026-12-08 by ADR 0029 until step 7 of `plans/close-the-loop.md`.** The user wants to
edit files from the solution tree; the recommendation is to do this before step 6 (Map / Plan /
Code switch) and before step D, which ADR 0022 allows.

**Goal:** open a file from the tree, the map or the Changes list, and edit it there: caret,
selection, typing, undo, copy/paste, save, C# colours. The diff marks stay and follow the text.

## Choices to confirm

1. **When typing starts.** Recommended: `Enter` or a click in the code puts the caret in the
   file and typing edits; `Esc` goes back to navigating (so `j`/`k`, `n`/`p`, `g` keep working
   there). Not a vim-style editor. Alternative: always editing, with every shortcut on `ctrl`.
2. **Unsaved changes.** Recommended: kept per file when you switch or zoom out, with a dot in
   the tree and a count in the footer; closing the window with unsaved files asks first.
   Nothing is saved on its own.
3. **Recording.** Saving changes the working tree only; recording a human edit in the decision
   log stays out (as ADR 0009).
4. **No new dependencies** for steps 1-6. The text is stored as lines (as today's `EditBuffer`),
   which is enough for source files; `ropey` only if measurements say so. Colours for languages
   other than C# each need a tree-sitter grammar crate: ask then.

## Steps (one commit or more each, tests with each, screenshots from step 2)

1. **Text buffer in core** (`concede_core::text_buffer`), pure and unit-tested: positions,
   selection, insert/delete/replace, word and line moves, indent of a new line, undo/redo that
   groups typing, find. Keeps the file's line endings, BOM and final newline exactly (the
   current code mode must not be copied here without checking CRLF). Property-style test:
   random edits, then undo everything, gives the original bytes.
2. **Editing surface in the app**, replacing the read-only list at Level 4: GPUI's
   `EntityInputHandler` (typing, IME, dead keys), caret, selection, mouse (click, drag, double
   and triple click, shift-click), scrolling that follows the caret both ways. Only rows in view
   are shaped. Written from GPUI's API; never from Zed's editor code (GPL). GPUI's own
   `examples/input.rs` (Apache-2.0) may serve as a reference; check its licence header first.
   New key context, so letters never trigger shortcuts while typing (ADR 0009).
3. **Commands:** undo/redo, cut/copy/paste, select all, save (`ctrl-s`), duplicate/move line,
   toggle comment, indent/outdent, find in file (`ctrl-f`). On macOS `cmd`.
4. **Saving safely:** write to a temporary file and rename. If the file changed on disk since it
   was read (an agent may be editing it), don't overwrite: say so and offer reload or overwrite.
   Saves refresh that file's marks and, in the background, the change set.
5. **Live diff marks:** removed lines stay ghost rows that the caret skips; added/changed lines
   follow the text as it is typed. Diff in the background against the base text; marks may lag a
   moment, the text never does. Needs a small line diff in core (today git does it); decide then
   between writing one and asking for `similar` / `imara-diff`.
6. **C# colours** with the tree-sitter grammar already in core (its `highlights.scm`),
   re-parsed incrementally on a background task; only rows in view are coloured.
7. **Retire the old code mode** (`EditBuffer`, `code_pane` in `main.rs`): the inbox's `c` opens
   this editor on the decision's lines instead.

Steps 1-4 make it usable; 5-7 finish it. ADR 0026 records the choices with step 1 and supersedes
ADR 0009.

## Not included

LSP (completion, go to definition, errors), multiple cursors, tabs, split views, folding,
replace, creating/renaming/deleting files (a follow-up on the tree), vim mode.

## How it is judged

- Every frame under 16 ms while typing in the largest source file at hand (20k lines), and a
  key press shows in the next frame.
- Scripted: `keys=` snapshots for typing, undo and save on scratch clones only (they write).
  Extend `examples/snapshot.ps1` so posted mouse drags can check selection.
- Round trip: open and save without edits leaves the file byte-identical (CRLF, BOM, no final
  newline, tabs, multi-byte text).
- By hand on Windows (IME/dead keys on a non-US layout), then Linux and macOS when available.
