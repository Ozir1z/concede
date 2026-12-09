# Plan: close the loop (ADR 0029)

Status: **accepted 2026-12-08.** Steps 1–3 done. From the review published at
https://claude.ai/artifact/1QANaJpLaqAtbJYgiQypet (private to the owner).

Each step: show its detailed plan, wait for the user's OK, small commits with tests, then
update `plans/prompts/CONTINUE.md` and `docs/STATUS.md`.

## 1. Housekeeping ✅ (2026-12-08)

Handoff trimmed to the current state and this roadmap; the old one is history in
`plans/prompts/continue-2026-12-08-before-review.md`. ADR 0029. `wip/editor-2b` stays parked.

## 2. Hardening ✅ (2026-12-08)

Six commits, each with tests (`debae6f`..`f4e113e`):

- Git: `--literal-pathspecs` on every call, `--no-renames` on diffs (a rename is delete +
  add), C-quoted paths unescaped, one shared diff argument list.
- Capture always exits 0 (a failed parse naming `capture` still captures; `catch_unwind`);
  only Edit/Write/MultiEdit/NotebookEdit are captures.
- Runs never lose work: every new non-ignored file is committed (count of command-made files
  shown); `ChangeStore::remove_empty_worktree` replaces the forced removal; early failures
  clean up; `concede run --prune`; the agent process is killed if dropped unfinished.
- Windows: run paths compared part by part (`relative_to`), `claude.cmd` found on PATH;
  `RunTail` keeps a split character's bytes. **Needs a check on Windows.**
- App: map reads carry a generation; a change-set read asked for during one re-runs after it;
  the story lens ripples one step only (Level 2 and `t`).
- Inbox: `Log` folds states once, `Concede::review_many`, `Concede::current_lines`; the app
  reviews and reads the log in the background, also at startup. **Needs a hands-on check:**
  approve/reject in the Stories view (`v`), and the startup "Reading the decision log…".

## 3. Run lifecycle into core ✅ (2026-12-09)

Three commits (`bd7ccf7`, `758133f`, `1c8d9da`), behaviour unchanged:

- `layout.rs` deleted (~900 lines); `redundant_edges` moved to `components`.
- `agent_run` split into `stream` (pure), `files` (disk + git), `process` (runners),
  `session`, `tests`.
- `RunSession` (`new` / `begin` / `follow` / `finish` → `RunOutcome`), `follow_run`,
  `prune_runs`; the CLI only parses and prints.
- Not done, on purpose: the worktree side still opens `GitCli` directly (a `ChangeStore` for
  the root can't open another worktree; worth a trait method only with a second backend).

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

One inbox model in core shared by the app and the CLI's `inbox`/`stories` output (the label
helpers are duplicated today). Logic to core: the architecture model (`ArchModel`, lens/ripple, relations, undeclared), the
change summary (`change_heat`, `changes::rows`, `tree_marks`, `build_rows`), run interpretation,
one agent palette for app and CLI. Split `main.rs` (`keymap`, `theme`, `chrome`, `inbox`,
`loading`, `frame_stats`). Edge cases: non-UTF-8 source files, types outside a namespace,
overload heat.

## Frozen until this plan is done

New agent-team features, Level 0 polish, docs and whiteboard, LLM-structured repos (after
step 5, reusing its plumbing).
