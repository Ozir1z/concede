# 0028. Agent runs are change sets on every level, not a side panel

- Status: accepted (user, 2026-12-05)
- Date: 2026-12-05
- Amends: ADR 0027 (the agent team's view). Builds on: ADR 0021 (live presence; the change
  set is the spine across levels; AI is not a sidecar), 0022 (two change layers, the
  Changes list), 0011 (Change Stories). Plan: `plans/run-overlay.md`.

## Context

The agent team proof of concept (ADR 0027) made runs visible, but mostly in a panel beside
the map: who did what, which files, steps, reports. On the map itself a run only shows as
dots on Level 1. Clicking a file jumps straight to Level 4 in a special "run version" mode.

The vision asks for something else. Presence shows *on the map*, at every level (pillar 10).
A change set is the spine: pick one and its footprint lights at every altitude, then drill
down to the diff (ADR 0021 §4). The AI is "not a sidecar". Today the app's change machinery
(heat, "show only changed", the Changes list, the story lens, Level 4 diffs) knows only the
user's checkout, so a run can't use any of it.

A run already has everything a checkout has: its worktree is a real checkout on its own
branch, with its own `.concede/` decision log (sub-agents record their decisions there).

## Decision

1. **Viewing a run means opening its worktree as a workspace.** Picking a run switches the
   app to a workspace rooted at the run's worktree, read-only, measured against the commit
   the run started from. Every level then works unchanged: the map, heat, "show only
   changed", the Changes list, the story lens and the Level 4 diff all show the run. A bar
   says which run you're looking at, and one key returns to your checkout, where you left it.
   This is the vision's "(project, story) is the unit of context", and the first step
   towards several workspaces (Mission control).
2. **Agent colours on top of the change heat.** Each changed file is attributed to the
   agents that changed it (file level first: the run knows which agent edited which file).
   Level 1 and Level 3 nodes carry the agents' colours, and the Level 4 gutter shows which
   agent changed a line's file. Clicking an agent filters the footprint to that agent, on
   every level. Line-level attribution (from the edits' content) can come later.
3. **The panel becomes a legend and a remote.** It lists the run's agents with colour, model
   and live status, picks the run to view, filters by agent, and keeps the details (report,
   refusals, steps) as detail on demand. It no longer is where the information lives.
4. **A run is a story.** The run's task is its intent; sub-agents record decisions under one
   intent named after the run, so Level 2 and the review flow (Change Stories) treat the run
   like any other story.
5. **Live, never stealing focus.** While a run is live, its workspace re-reads its change set
   as the agents edit (throttled, off the UI thread), so you watch the footprint grow. A run
   starting doesn't switch your view: the panel shows it, and you choose to look.
6. **Your checkout keeps the dots.** On your own checkout's Level 1, projects a live run
   touches still get agent-coloured dots, so a run is visible without switching.

## Alternatives rejected

- **Project the run's diffs onto the checkout's map.** No second workspace, but the map is
  built from your files: types the run added don't exist there, line numbers don't match,
  and the run's decisions live in another `.concede/`. Every level would need a translation
  layer that a worktree workspace gets for free.
- **Keep the panel as the main view and add more detail to it.** The sidecar the vision
  rejects; it keeps the run out of the levels.
- **Switch the view automatically when a run starts.** Steals focus (a standing principle);
  the panel and the dots announce it instead.
- **Line-level agent attribution now.** Needs the edits' content matched to diff hunks;
  file level answers "who touched this" for a first version.

## Consequences

- The app needs more than one `Workspace` (one active), and background reads must check
  they still belong to the active workspace when they land.
- A run whose worktree was removed can't be viewed as a workspace. If it was merged, its
  changes and decisions are in the checkout; if dropped, they're gone. The panel says so.
- The run's details stay reachable, but the panel's "open the run's version" mode for
  Level 4 (ADR 0027 step 5) is replaced by real Level 4 in the run's workspace.
