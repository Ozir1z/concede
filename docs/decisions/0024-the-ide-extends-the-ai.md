# 0024. The IDE extends the AI: show what it read, what must change, what it missed

- Status: accepted (direction; visuals still iterating)
- Date: 2026-12-02
- Builds on: ADR 0020 (level templates), 0021 (live presence, no mascot), 0022 (IDE you
  can work in), 0023 (LLM-structured repos).
- Built: reads capture and blind spots, close-the-loop step 6 (ADR 0032).
- Mockups: https://claude.ai/artifact/DkgueioT2BAxdQDn1TwxdX (private to the owner)

## Context

The user wants feedback on what the AI has looked at and where things have to change, so
the IDE is an extension of the AI. Today capture records edits only.

## Decision

1. **Three views of one task, one selection.** *Map* (home) to watch, *Plan* to agree,
   *Code* to work in. Switching is one action and keeps the selection. Giving the AI a task
   moves to Plan.
2. **One vocabulary everywhere.** Blue: the AI opened it. Dashed/striped amber: has to
   change. Solid amber: changed. Red: affected, never opened. Reads are quieter than
   changes. Shape or label backs up colour.
3. **Blind spots are facts.** Affected (from the dependency map) minus opened (from
   capture). "Has to change" is the AI's stated plan, so it is labelled as opinion.
4. **The AI waits at the plan only for big tasks or critical code**; small ones run.
5. **Capture reads** as well as edits, through the same hook path. "Opened" is a lower
   bound: searches and shell commands can expose code without a read event, so the UI says
   "no recorded read" where precision matters.

6. **Dependency lines are optional and off by default** (user, 2026-12-02). Projects sit in
   groups; selecting one marks "uses" and "depends on". A toggle draws the lines. Undeclared
   dependencies keep an always-on badge, so hiding lines never hides a problem.

## Alternatives rejected

- **Plan or code as home.** The map was the most natural first screen; both are one step away.
- **Always wait at the plan.** Too much friction for small work.
- **A second model to find blind spots.** The graph and the read log answer it deterministically.

## Open

- What counts as a big task.
