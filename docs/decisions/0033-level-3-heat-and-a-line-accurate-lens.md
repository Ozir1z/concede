# 0033. Level 3 heat and a line-accurate story lens

- Status: accepted
- Date: 2026-12-09
- Builds on: ADR 0021 (change heat, unreviewed amber), 0022 (two layers), 0029 (one-step
  ripple), 0032 (blind spots).

## Context

Level 1 showed the change set and the story lens; Level 3 showed neither (only the newest
run's touch dots). The lens counted a story's files per project, so editing one method lit a
project like rewriting it, and the lens didn't go past Level 2. Core already projected a
change set onto map nodes (`ChangeSet::node_heat`), and the inbox read already knew where each
unreviewed decision's lines are now (`Concede::current_lines`).

## Decision

1. **Level 3 draws node heat like Level 1 draws project heat.** Uncommitted work is loud,
   the branch's commits are quiet, and amber means unreviewed. Type cards and chips get
   the border plus a fill by how much changed. Member rows get a faint fill plus a 2px
   edge, because a one-line change tints too little and rows have no border. A collapsed
   card says how many of its hidden members changed. Namespace headers and the Level 3
   header say "N changed".
2. **Node heat is built where the component heat is,** on the UI thread when the change set
   arrives. `node_heat` groups spans by file first, so each node compares only with its own
   files' spans: 0.3–1 ms on eShopOnWeb in a debug build (`CONCEDE_FRAME_TRACE`).
3. **A story's change set comes from its lines.** `ChangeSet::from_story_lines` takes where
   its unreviewed decisions' lines are now and merges overlapping or adjacent lines. Heat
   and the lens then share one projection. The lens counts lines per project. The examples
   (`CONCEDE_FIXTURES`) know only files and still count files.
4. **The lens carries into Level 3 when you zoom in from Level 2.** The story's types and
   members take the change colour. Types using a changed type directly get the ripple
   border (one step). The change set's heat steps back, as on Level 1. The view starts on
   the first type the story changed. Zooming out, or in from Level 1, drops the lens.
5. **The vocabularies don't collide.** The selection's accent wins over change, change
   wins over the lens ripple, and the ripple wins over read/unread (ADR 0032). Changed
   types are never "read" or "unread".

## Alternatives rejected

- **Node heat on the background task with the map.** The heat depends on the loaded map
  and on a run's agent focus, both of which change on the UI side. Indexing made it cheap
  enough to keep it simple.
- **Tinting member rows by fill only.** Invisible for small changes, which are the common ones.
- **A separate lens colour at Level 3.** Level 1 already uses the change amber for what a
  story touched; one colour per meaning.

## Limits

- The lens only covers unreviewed decisions (the inbox's stories), like Level 2 before.
- A deleted line shows only where the lines around it are now.
