# 0034. Editor follow-ups: live marks, colours, find, line commands

- Status: accepted
- Date: 2026-12-09
- Builds on: ADR 0026 (the Level 4 editor), 0021/0022 (change marks, two layers).

## Context

The 7b editor hid its diff marks as soon as the buffer was modified, drew plain text, and had
no find or line commands. Those are the gaps you hit within minutes of typing. Two
constraints shaped the fixes: no work over 16 ms on the UI thread, and all git access through
`ChangeStore`, so the marks can't call git per keystroke.

## Decision

1. **Marks follow typing, diffed in memory.** On open, core's `line_diff::unapply` rebuilds
   the file at the branch base and at HEAD from the change set's hunks (no git call). After
   each edit, a background job diffs the buffer against both (`line_diff::live_marks`, Myers
   with a fallback past 1,000 edits): amber for lines changed since HEAD, the dim mark for
   branch-only lines, and a red tick where lines were removed. The footer counts the changes.
   One job runs at a time. When it returns to an older buffer, the next frame starts another,
   so there's no fixed delay and no pile-up. A result for texts a re-read has replaced is
   dropped (`Arc::ptr_eq`). After a save, the marks come from git again and match
   `git diff`.
2. **C# colours from tree-sitter's own highlight query.** It's the grammar the code map
   already uses and the query that ships with it, so there's no new dependency. Core
   (`highlight::Highlighter`) returns per-line byte spans tagged with a small `Style` set,
   and the app owns the palette. The query lists general patterns before specific ones, so
   captures are painted in order and the later one wins. After an edit a background job
   parses again; until it returns, a line keeps the colours of the same text (looked up by
   a hash of the line), so lines below an insert don't flash.
3. **Find is a bar over the code, with typed text routed into it.** While the bar is open,
   the input handler sends text to the query rather than the buffer, and the moving keys are
   swallowed. Enter/F3 and shift-Enter/shift-F3 step through and wrap round, every match in
   view is tinted, and Esc leaves the match selected. Smart case: the case only matters
   when the query has a capital (`text_buffer::smart_case`).
4. **Line commands live on `TextBuffer`, one undo step each:** `duplicate_lines`,
   `move_lines`, `toggle_comment(prefix)` (at the smallest indent; `line_comment_for(path)`
   picks `//` or `#`). They share a general `edit_lines` with indent and outdent.
5. Every new key has a `keymap.conf` name: `find`, `find_next`, `find_prev`,
   `duplicate_line`, `move_line_up`, `move_line_down`, `toggle_comment`.

## Alternatives rejected

- **`git diff` of the buffer per keystroke** (write a temp file or pipe to git): a process
  per edit, and it goes around `ChangeStore`. The in-memory diff takes 0.1 ms on CatalogItem
  and about 22 ms on a 5,580-line file in a debug build, off the UI thread.
- **Incremental tree-sitter parsing** (`Tree::edit` with the `take_line_changes` journal): a
  full parse of a 5,580-line file takes about 60 ms in the background, and the line-hash
  carry-over hides the gap. Worth it only if large files show lag.
- **Shifting old colour spans by the edit journal:** the line-hash lookup does the same for
  unchanged lines, with less code and no ordering issues between edits and parses.
- **A find field as a separate focused element:** GPUI would need a second input handler and
  focus juggling. Routing the one handler by state is simpler and keeps IME text working.

## Not done (later)

Map heat for unsaved edits, replace, colours for other languages, IME composition shown in
the find bar (committed text arrives; the composition isn't drawn there).
