# Plan: agent runs on every level (ADR 0028)

Goal: a run is a change set you look at through the normal levels, in agent colours, with
the panel as legend and remote. Builds on the agent team proof of concept
(`plans/agent-team.md`). Each step ends with tests, screenshots of a real run
(`scratch/team-live`, `scratch/eshop`), and an updated handoff.

## Steps

1. **More than one workspace.** `ConcedeRoot` holds your checkout's workspace plus, when
   picked, a run's. Switching keeps each one's place (level, selection, scroll). Background
   reads (map, change set, code) carry a workspace id and are dropped if they land on
   another one. No visible change yet except the plumbing; tests for the guard.
2. **View a run.** From the panel (click "view" or a key on the run), open its worktree as a
   read-only workspace. Its change set is measured against the run's `base` commit (core:
   `Concede::change_set_since(base)`), so a run started from a feature branch shows only
   the run's work. A bar on top: "agent run · <task> · <branch> · Esc/`w`… back to your
   checkout". Code mode and review writes are off in a run workspace. Level 4 opened from
   the panel now goes through this workspace; the step-5 "run version" mode is removed.
3. **Agent colours.** Core: attribute changed files to agents (from the run). Level 1 boxes
   and Level 3 nodes show the agents' colours beside the change heat; the Level 4 gutter is
   tinted per agent; the Changes list shows the agent dots. Clicking an agent in the panel
   filters the footprint to that agent on every level (click again to clear).
4. **Live.** While the viewed run is live, re-read its change set when new events arrive,
   at most every 2 s, keeping the reader's place (the code view already can).
5. **A run is a story.** `concede run` gives sub-agents one intent named after the run (role
   rules + lead text); the story lens (Level 2) and the story inbox show the run's story.
6. **The panel as legend.** Slim rows: colour, role, model, status, activity; the run's
   "view" action; agent filter; details on demand (the current expanded view). Keyboard:
   keys to move between agents and to view the run.

Later, separate plans: capture hooks as a second live source (hand-started Claude Code
sessions show too), the ripple along edges, Level 0 lanes for runs, line-level attribution.

## Decisions to confirm

- Viewing a run = switching to its worktree workspace (ADR 0028 §1). Recommended.
- File-level agent attribution first.
- A starting run never switches the view by itself.
