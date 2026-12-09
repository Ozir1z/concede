# 0032. Blind spots from reads: modified lines, one step, the task on screen

- Status: accepted
- Date: 2026-12-09
- Builds on: ADR 0024 (show what the AI read and what it missed), 0028 (runs are change sets
  on every level), 0031 (an agent from a node).

## Context

ADR 0024 asks for blind spots as facts: affected (from the dependency map) minus opened
(from capture). Building it (close-the-loop step 6) meant settling what "read", "affected"
and "the task" are, cheaply enough to work out on the UI thread next to the heat.

## Decision

1. **Reads come from the same hook as edits.** `concede capture` on `Read` and `Grep`
   (matcher `Edit|Write|MultiEdit|NotebookEdit|Read|Grep`) appends one line per file to
   `.concede/reads/<session>.jsonl`. A `Read` records the line range it showed. A `Grep`
   showing matching lines counts as opened at those lines. A `Grep` listing file names
   only counts as "searched": the agent knew the name, not the code. `Glob` shows names only
   and isn't recorded. The folder is git-ignored (`.concede/.gitignore`): reads are many
   and local, unlike decisions and captures.
2. **Changed means existing lines were modified or removed.** Code that already exists
   can't use members that were only added. With "any edited file", eShopOnWeb showed 20
   blind spots for a change that only added members. `modified_ranges` reads the change
   set's hunks; a type is changed when its declaration overlaps them.
3. **Affected is one step:** the types that use a changed type (like the story lens and
   `t`), minus types in edited files. A blind spot is an affected type whose declaration
   the task never saw. A partial read counts where it overlaps the declaration.
4. **The task is the one on screen.** In a run's workspace it's the run's stream (every
   agent's reads and edits) against the run's change set. In your checkout it's the reads
   of the sessions whose captures touch the change set on screen, against that change set.
   Nothing shows when no recorded session touched the changes.
5. **One vocabulary, always on.** Blue (quieter than change) for code read but not changed.
   Red for blind spots: an "N unread" badge on Level 1 projects, a red border and "unread"
   on Level 3 cards and chips, and a footer line naming them ("no recorded read", because
   a shell `cat` leaves no read). The agent panel sums up a run in one line. Like
   undeclared dependencies, it's on without a toggle so a problem is never hidden.
6. **Cheap enough for the UI thread.** Reads are loaded on the background executor (after
   each change-set read, and when the watcher sees `.concede/reads/` change). Working out
   the blind spots is one pass over the edges into changed types: under 1 ms on eShopOnWeb
   in a debug build (`CONCEDE_FRAME_TRACE` logs it).

## Alternatives rejected

- **Any edited file makes its types changed.** Far too loud: added members affect nobody.
- **Transitive affected.** Everything turns red. One step matches the story lens; deeper
  ripple can come with member-level references.
- **Committing reads.** They're noisy, per-machine and private to the working session.
- **A model judging what's affected.** The graph and the read log answer it
  deterministically (ADR 0024).

## Limits

- Type-level: a modified method makes every user of its type affected, whichever member
  they call. Member-level precision needs references by member (with step 7's
  line-accurate projection).
- In the checkout, the branch layer counts too: blind spots are judged against everything
  on screen, with the reads of every session behind any of it.
- A run's stream records reads by file (whole file), not by range.
