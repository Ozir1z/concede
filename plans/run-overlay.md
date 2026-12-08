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

## Progress

- **Step 1 done** (2026-12-05): `ConcedeRoot` holds the workspace on screen plus parked
  ones (`switch_workspace`, `open_workspace`); each `Workspace` has an id, and the map,
  change-set and code reads drop results that land after a switch. Per-workspace state
  (queued code read, change loading, loading timer) moved into `Workspace`; the agent watch
  moved to the window and watches the checkout the window opened on.
- **Step 2 done** (2026-12-05): `o` or the panel's "View this run on the map" opens the
  newest run's worktree as a read-only workspace (`run_view.rs`), measured since the run's
  start (`Concede::change_set_since`, `ChangeStore::diff_since`; older runs: `run_base`
  finds where the branch split off). A bar on top names the run; `o` or a click goes back
  to the checkout, where it was left. Reviews and code mode are off there. Files clicked in
  the panel open at Level 4 inside the run's workspace; ADR 0027 step 5's "run version"
  mode is removed. Found and fixed: a double `o` could open two workspaces; the agent watch
  waited 0.5 s before its first check. Snapshot: `viewrun`, `runfile=<n>`,
  `CONCEDE_SNAPSHOT_LOG`, and the state line says `checkout` or `run`.
  Noticed: the run's own decision and capture files count as changed files ("3 files").
- **Step 3 done** (2026-12-05): the expanded agent is the focus. Agent dots (filled =
  changed, ring = read) on Level 1 boxes, Level 3 type cards and Changes list rows, in
  every workspace; with an agent focused only its dots show, and in a run's workspace the
  heat, "show only changed", Changes list and footer narrow to its files
  (`BranchChanges::only_files`; the whole set is kept in `Workspace::changes_all`, so no git
  on focus). Level 4 in a run's workspace: a file one agent changed has its gutter in that
  agent's colour and "by <role>" in the footer. Checked on an eShopOnWeb haiku team run
  (coder → Basket.cs, tester → a new test file; $0.02).
  Noticed: Level 3 still shows no change heat of its own (only the agent dots).
- **Step 4 done** (2026-12-05): while the newest run is the workspace on screen, new
  events re-read its change set (at most every 2 s, and once when it finishes;
  `run_view::follow_live_run`), keeping the reader's place. Checked live on eShopOnWeb: the
  app opened before any edit, and ApplicationCore and the tests lit up as the coder worked.
  Gaps: the map (Level 3 types, the tree) isn't re-read, so files an agent creates show in
  the Changes list but not as new types until the run is viewed again; Concede's commit
  after the run doesn't grow the stream, so the last refresh can still call the work
  "uncommitted".
- **Step 5 done** (2026-12-05): `concede run` gives the whole run one intent, its id's task
  words (`run_slug`): `Team::intent` reaches every role prompt and the lead (solo too).
  Checked live: a haiku pair run's two decisions (coder, then its fix pass) both carry
  `add-a-clear-method-to-basket`, and the run workspace's story inbox shows them as one
  story. Noticed: the story inbox still hints review/edit keys, which are off in a run.
- **Step 6 done** (2026-12-06): agent rows are one line (colour, role, model, what it's
  doing or changed, status); only the focused agent shows its details; the run-wide
  "Changed" list is gone (the Changes list and the map carry it), the footer counts the
  run's files. `]` / `[` step the focus through the agents and back to everyone (keymap:
  `next_agent`, `prev_agent`). In a run's workspace the story inbox's hints drop review
  and edit, the bar and footer show the agent keys, and Level 4 says "read-only: an agent
  run". Refused commands show relative paths, `(checkout)/` for the checkout's own. The
  lead's text: start the reviewer only after the coder has reported, the docs writer always
  goes last, and don't call the work uncommitted (Concede commits it).

## Follow-ups (small, noticed along the way)

- ~~The run's own decision and capture files (`.concede/*.json`) count as changed files.~~
  **Done 2026-12-07:** `strip_concede` in `concede.rs` drops everything under `.concede/`
  from the displayed change set (both layers), so run bookkeeping no longer shows as changed
  files, line counts or heat. Core test.
- Level 3 has no change heat of its own, only the agent dots.
- During a live run the map isn't re-read, so new files show as types only on a new view.
- ~~The last refresh after a run can still call the work "uncommitted" (Concede's commit
  doesn't grow the stream).~~ **Done 2026-12-07:** Concede appends a terminal `committed`
  line to the run stream right after it commits (its own `"concede"`-typed line, carrying the
  commit id). The stream grows, so the app's poll loop re-reads the now-committed worktree and
  the work moves from "uncommitted" to "on the branch". Robust to a slow commit — the re-read
  is driven by the line landing, not by timing. `Run` gained a `committed` field.
- ~~The coder's colour (amber) is the change heat's colour: its dot next to "on branch" on a
  Level 1 box reads as heat.~~ **Done 2026-12-07:** the agent palette (app + CLI, kept in
  sync) now skips the amber band — grey lead, then blue, green, magenta, violet, red.

Later, separate plans: capture hooks as a second live source (hand-started Claude Code
sessions show too), the ripple along edges, Level 0 lanes for runs, line-level attribution.

## Decisions (confirmed by the user, 2026-12-05)

- Viewing a run = switching to its worktree workspace (ADR 0028 §1).
- File-level agent attribution first.
- A starting run never switches the view by itself.
