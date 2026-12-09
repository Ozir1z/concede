# Plan: close the loop (ADR 0029)

Status: **accepted 2026-12-08.** Step 1 done. From the review published at
https://claude.ai/artifact/1QANaJpLaqAtbJYgiQypet (private to the owner).

Each step: show its detailed plan, wait for the user's OK, small commits with tests, then
update `plans/prompts/CONTINUE.md` and `docs/STATUS.md`.

## 1. Housekeeping ✅ (2026-12-08)

Handoff trimmed to the current state and this roadmap; the old one is history in
`plans/prompts/continue-2026-12-08-before-review.md`. ADR 0029. `wip/editor-2b` stays parked.

## 2. Hardening (one or two sessions)

Every fix with a test that fails before it.

- **Run cleanup never loses work** (`concede-cli/src/run.rs:172`, `git.rs:230`): remove a run's
  worktree only when it has no untracked files and its branch has no commits beyond the base;
  never `--force`, never `branch -D` on a branch with commits. Commit untracked files the run
  created (not ignored ones) instead of leaving them out. `concede run --prune` lists and
  removes finished, empty runs. Clean up the worktree on early errors; kill the child process
  when reading its stream fails.
- **Capture always exits 0** (`concede-cli/src/main.rs:21`): detect `capture` before clap
  parses; wrap it in `catch_unwind`; log failures to `capture-errors.log`.
- **One hardened git invocation** (`git.rs`): `--literal-pathspecs` in `run_git`,
  `--no-renames` on the diffs (a rename shows as delete + add), C-quoted path unescaping, one
  shared diff-argument helper.
- **Windows-safe run paths** (`agent_run.rs:349`): compare paths component-wise, not by a
  `"{cwd}/"` string prefix; find `claude.cmd` on Windows.
- **Inbox off the UI thread**: core `InboxView` (one log load, why-ranges batched) shared by
  the CLI and the app, `Concede::review_many`, `Log` indexed so `state` isn't O(events) per
  decision; the app loads and reloads it in the background. Startup no longer waits on it.
- **App loads**: a generation tag on map loads; a dirty flag on change-set loads so a request
  during a read runs again when it lands.
- Small: UTF-8 split across `RunTail` polls; capture checks the tool name; `t` marks only
  direct dependents.

## 3. Run lifecycle into core

`concede_core::run_session::RunSession` over `AgentRunner` + `ChangeStore`: worktree, header,
follow the stream, commit, committed marker, cleanup. The CLI prints; the app (step 5) starts
one. Tested with recorded streams. Also: delete `layout.rs` except `redundant_edges`, split
`agent_run.rs` (stream model / run storage and tail / run-on-git), take `&impl ChangeStore`
instead of `GitCli::open`. Behaviour unchanged.

## 4. Live presence for the checkout

`notify` (user agreed) watches the worktree and `.concede/` in the background; ignored paths
and `.git/` internals are skipped (but HEAD / index moves trigger a re-read). Debounced
change-set re-read with the dirty flag; heat fades in as edits land; the map re-reads when
`.cs`/`.csproj` files are added or removed. Works for any agent, including Claude Code in a
terminal, and for edits in another editor. Done when: Claude Code edits eShopOnWeb from a
terminal and the map changes as it works. Plus the `e` key: open the selected file at its line
in the user's editor (`$CONCEDE_EDITOR`, else `code -g` / the OS default).

## 5. Step D: an agent from a node

Select a node, press a key, type the intent: a `RunSession` starts (in place or in a worktree)
with the node as context and shows live (ADR 0028 overlay). Fake agent: a recorded stream
replayed at human pace through `AgentRunner`, the default until a real model is connected
(ADR 0023 §7: detect `claude` on PATH).

## 6. Reads capture and blind spots (ADR 0024)

Capture Read/Grep/Glob as reads; "opened" shows quietly, "affected, never opened" in red; the
fake agent's stream includes reads and one blind spot.

## 7. Finish the spine, then the editor

Level 3 heat from node heat; the story lens on the core projection (line-accurate). Then the
editor from step 2b (`wip/editor-2b`), first separating "refresh the marks" from "replace the
view" in `refresh_code` so a change-set refresh can't overwrite unsaved edits. Retire
`EditBuffer` and the old code mode with it.

## Also from the review (fold in where it fits)

Logic to core: the architecture model (`ArchModel`, lens/ripple, relations, undeclared), the
change summary (`change_heat`, `changes::rows`, `tree_marks`, `build_rows`), run interpretation,
one agent palette for app and CLI. Split `main.rs` (`keymap`, `theme`, `chrome`, `inbox`,
`loading`, `frame_stats`). Edge cases: non-UTF-8 source files, types outside a namespace,
overload heat.

## Frozen until this plan is done

New agent-team features, Level 0 polish, docs and whiteboard, LLM-structured repos (after
step 5, reusing its plumbing).
