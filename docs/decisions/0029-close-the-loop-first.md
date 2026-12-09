# 0029. Close the loop first: harden, live presence, agent from a node, then the editor

- Status: accepted (user, 2026-12-08)
- Date: 2026-12-08
- Amends: the order in ADR 0022 (D before C is restored and made firm), ADR 0026 (the editor
  is parked after step 2a), ADR 0027 (the agent team is frozen at its current scope).
  Follows ADR 0021 (live presence is the heart of the thesis). Plan: `plans/close-the-loop.md`.

## Context

A full review of the plan and the code (2026-12-08) found the core healthy (254 tests,
atomic record writes, all git in one module) but the course drifting. ADR 0021 pulled live
presence forward on 2026-11-30. Eight days later it works only inside a `concede run`
workspace (polled every 2 s). An agent editing the user's own checkout shows nothing until the
app reopens, so the default case is still prompt-and-wait. Meanwhile each hands-on session
opened a new direction (grouped map, solution tree, agent team, run overlay, editor), and the
step before it was paused rather than finished.

The review also found bugs that can lose work or disturb the agent: `concede run` cleanup
force-removes untracked files and agent commits; `concede capture` can exit 2 (a blocking code
for Claude Code); approve/reject runs git on the UI thread; renames vanish from the change set;
paths reach git as glob patterns; run paths likely stay absolute on Windows.

## Decision

1. **Order, firm:** (1) housekeeping, (2) hardening, (3) the run lifecycle moves into core,
   (4) live presence for the checkout, (5) step D, an agent from a node, with a fake agent that
   replays recorded streams, (6) reads capture and blind spots (ADR 0024), (7) Level 3 heat and
   the story lens on the core projection, then the editor from step 2b.
2. **Finish or drop a step before starting the next.** A new idea from a hands-on session goes
   on the roadmap list, not in front of the current step, unless the user says it jumps the
   queue.
3. **File watching uses the `notify` crate** (user agreed): the standard cross-platform
   watcher. Polling was the alternative: no dependency, but slower and heavier on big repos.
4. **An "open in your editor" key** (`e`) is the stopgap while the editor is parked
   (VISION's escape hatch).
5. **The agent team is frozen** at its current scope: kept, fixed, nothing new.
6. **Small calls** (user left them to Claude): the `d` lines toggle stays, off by default
   (ADR 0024 §6); the story lens marks only *direct* dependents as "may be affected", on
   Level 2 and in "show only this task" (`t`) alike.

## Alternatives rejected

- **Editor first**: the user edits at Level 4 daily, but the editor is what every IDE has; the
  live map is what only Concede has, and `e` covers editing meanwhile.
- **Polling the working tree instead of a watcher**: no dependency, but a full change-set read
  every few seconds is heavy on a 2,700-file Windows repo.
- **`gix` now for the change set**: most git bugs found are output-format quirks that three
  flags fix; revisit only if the sub-second target still matters once the watcher exists.
- **Keep extending the agent team**: it is started from a terminal, which breaks "no context
  switch"; step D is the front door.
