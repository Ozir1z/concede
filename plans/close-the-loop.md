# Plan: close the loop (ADR 0029)

Status: **accepted 2026-12-08.** Steps 1–3 done; 4 and 5 built, awaiting the user's checks. From the review published at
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

## 4. Live presence for the checkout ✅ built 2026-12-09 (awaiting the user's live check)

Four commits (`64a7ba9`, `512d4b8`, `8d31fe0`, `bf3a0d2`), ADR 0030:

1. **Core watcher** `concede_core::watch`: one recursive `notify` watcher; batches after 250 ms
   quiet (max 1 s) classified into `Refresh { changes, map, inbox }`; ignored paths dropped via
   `ChangeStore::ignored` (`git check-ignore -z --stdin`). `run_git` writes stdin on a thread
   (large inputs deadlocked).
2. **App wiring** (`live.rs`): every workspace starts a watcher; a 100 ms tick drains it and
   starts the existing reads. A map re-read keeps the old map on screen and restores level,
   selection and tree folds by name (`MapPlace`, `FileTree::keys`). Level 4 follows through
   `refresh_code`. Parked workspaces keep stale marks until shown.
3. **Pulse:** a Level 1 box whose heat changed from a watcher read glows and fades (1.4 s).
4. **`e`:** opens the Changes list / tree / Level 4 / Level 3 selection at its line in
   `$CONCEDE_EDITOR` (template), else `code -g`, else the OS opener (`concede_core::editor`).

Checked by Claude on eShopOnWeb (Windows, snapshots): shell edits light the project within
~1.5 s, ignored `obj/` files don't count, a map re-read keeps Level 3 and the selection, an
idle app stays quiet, frames under 5 ms, the pulse caught mid-glow, `e` hands over the right
file and line (a fake editor recorded them).

**Done when (the user):** Claude Code edits eShopOnWeb from a terminal and the map changes as
it works. Also worth a look: `e` with your real editor, and how the pulse feels.

Not done, on purpose: a `.cs` content edit doesn't re-read the map (a new type in an existing
file shows after the next added/removed file); Level 3 doesn't pulse (Level 3 heat is step 7).

## 5. Step D: an agent from a node ✅ built 2026-12-09 (awaiting the user's check)

Five commits (`d91199e`, `4043084`, `3f5cb86`, `ff9f559`, plus docs), ADR 0031:

1. **Fake agent** `FakeRunner`: plays Claude Code's stream format at a human pace (800 ms
   per turn, `$CONCEDE_FAKE_PACE`) and really applies Write/Edit/MultiEdit in the run's
   folder, never outside it. `concede run --fake <script>`; `examples/fake-agent/eshop-stock.jsonl`.
2. **Node context and agent choice**: `NodeTarget`, `task_prompt` (intent first, node
   below), `choose_agent` (`$CONCEDE_AGENT`, else Claude Code when `claude` is on PATH, else
   fake). With no script the fake agent makes one from the node: Read, Grep, a TODO comment
   at the declaration. That works in any repository.
3. **`MapRun`** in core: the whole run in one call, with an absolute root. Runs are named
   after the task's first line.
4. **App `i`**: a prompt over the map. Tab switches the agent, shift-Tab the worktree or
   checkout. The run goes on its own thread. Once its folder exists it opens as its
   workspace at the same level and node. The panel says how it ended. `bind intent = …`.

Checked by Claude on eShopOnWeb with the fake agent (Windows, snapshots):
- the prompt;
- a worktree run that opens live at Level 3 on the method and commits;
- a checkout run on a project that marks the csproj, with ApplicationCore shown as "changed";
- frames under 9 ms.

**Done when (the user):** select a node, press `i`, type an intent. The fake agent's edits
show up live on the run's map. With `claude` on PATH (Tab to Claude Code), a real run does
the same. Not tried by Claude: a real Claude run from `i` (it spends tokens).

Not done, on purpose: closing the app mid-run ends the run (`concede run --prune` cleans
up); one map run at a time; the fake agent records no decisions (reads are step 6).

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
