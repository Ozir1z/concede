# 0022. An IDE you can work in: branch changes, diff, agent from a node, editor, context panel

- Status: accepted
- Date: 2026-12-01
- Amends: the Phase 4 roadmap in `docs/STATUS.md` (pauses the rest of step 5b/5c).
  Follows ADR 0020 (level templates) and ADR 0021 (change set as the spine, live presence).

## Context

First hands-on session on a real work solution (a 9-project .NET repo, on Windows). The
verdict: the map is liked, but "it doesn't feel like an IDE yet — it feels like an
overview of code. It needs to feel like you can get to work." Concretely:

- **No local changes visible.** The repo's working tree was clean; its branch had a commit
  ahead of `main`. Heat only shows *uncommitted* changes versus HEAD, which is the wrong
  default for real work: what a developer means by "my changes" is the branch — what a
  pull request would show.
- **No git diff anywhere.** Level 4 highlights the zoomed node, not what changed.
- **Level 4 is read-only.** You should be able to select and edit code where you land.
- **Lost context while zooming.** Each level replaces the last; there is no persistent
  "where am I, and what's next to it".
- **No agent integration.** The thesis (ADR 0021) is that agents work *inside* the surface
  with live presence, but nothing launches one yet.

## Decision

Pause the rest of step 5b (Level 3 tint, story-lens rewire) and 5c (ripple), and do an
**"IDE you can work in"** phase first, in this order:

- **A. Branch change set + inline diff + Changes list (small).** The default change set
  becomes *the branch*: everything since `HEAD` left the default branch (merge-base with
  `origin/HEAD`, falling back to `main`/`master`) **plus** uncommitted edits — one
  `git diff` against the merge-base. On the default branch itself, or with no base found,
  it falls back to uncommitted-versus-HEAD. Level 4 shows the diff inline (added/changed
  lines marked in the gutter, removed lines as ghost rows) and a Changes list jumps
  straight to each changed file.
- **D. Run an agent from a node (medium–large).** Select a node, press a key, type the
  intent; Claude Code runs headless in the repo with that node as context. Its edits land
  as live heat on the map and in the decision log through the existing capture hook. This
  is live presence v1 (pillar 10) arriving through the front door instead of a watched
  terminal.
- **C. A real editor at Level 4 (large).** Mouse and keyboard selection, undo/redo,
  tree-sitter highlighting, save — on GPUI primitives (no Zed editor code, ADR 0008/0009).
  "A good-enough editor", per VISION's principles; LSP later.
- **B. Context panel (medium).** A persistent left panel: the zoom path as an expandable
  outline (siblings at each level, for jumping sideways) and the Changes list under it,
  with the canvas keeping the main area.

A first because it fixes what was seen today; D before C because the agent is the
differentiator and does most of the editing; B last because it organises what A, C and D
build. The user may swap C ahead of D if hand-editing turns out to matter more day to day.

## Alternatives rejected

- **Finish 5b/5c first.** More heat polish on a product you can't work in yet; the
  first real session said the gap is workability, not more overview.
- **Make the levels an accordion.** It keeps context but squeezes the canvas, which is
  what makes Concede different. A side panel keeps context and the canvas.
- **Keep uncommitted-vs-HEAD as the default.** Correct but empty most of the time on a
  feature branch; the branch is what people review and what a PR shows. Uncommitted-only
  stays available as the fallback (and later as a toggle).
- **Embed a terminal for the agent.** Violates "no context switch" (ADR 0021); the agent
  is launched from, and shows on, the map.
