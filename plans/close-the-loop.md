# Plan: close the loop (ADR 0029)

Status: **accepted 2026-12-08.** Steps 1–3 and 7a done; 4, 5, 6, 7b and 7c built, awaiting
the user's checks. All steps of this plan are built. From the review published at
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

## 6. Reads capture and blind spots ✅ built 2026-12-09 (awaiting the user's check)

Five commits (`0377aab`, `ee1b446`, `c813818`, `572e8ec`, `d2454cf`, plus docs), ADR 0032:

1. **Reads capture**: the hook on `Read` and `Grep` appends to `.concede/reads/<session>.jsonl`
   (git-ignored). A Read keeps its line range; a Grep with lines counts as opened, a Grep
   listing names as "searched". Glob isn't recorded (names only). Payloads checked against
   a real (haiku) Claude Code session.
2. **`Seen` and `blind_spots`** in core: affected = users of a changed type (one step), minus
   what was seen. `Log::sessions_touching` finds the sessions behind a change set.
3. **Only modified lines affect users** (`modified_ranges`): added members can't be used by
   existing code. On eShopOnWeb this cut 20 false blind spots. The watcher refreshes on new reads.
4. **App**: blue for read-not-changed, red "N unread" on Level 1, red border and "unread"
   on Level 3, and a footer line plus an agent-panel summary ("no recorded read").
   In a run: the run's stream. In the checkout: the reads of the sessions behind the changes.
5. **Fake agent**: also reads a type the node uses (`NodeTarget::uses`) and modifies the
   declaration's line, so its users count as affected and show red.

Checked by Claude on eShopOnWeb (snapshots):
- A fake run on CatalogItem: BaseEntity is blue, and 21 types show red, UpdateCatalogItemEndpoint
  among them.
- A simulated hook session in the checkout (two reads and an edit fed to `concede capture`)
  gives the same picture.
- Working out the blind spots takes under 1 ms; frames stay under 10 ms.

**Done when (the user):** with the new hook matcher (`docs/capture.md`), a Claude Code session
in the checkout shows its reads in blue and the users it never opened in red. The same holds
for `i` with the fake agent.

Limits (ADR 0032):
- Blind spots are type-level: a modified method marks every user of its type.
- In the checkout, the branch layer counts too.
- A run's stream records reads per file.

## 7. Finish the spine, then the editor

### 7a. Level 3 heat and a line-accurate lens ✅ built 2026-12-09

Four commits (`70fec53`, `4a16664`, `8a2f951`, plus docs), ADR 0033:

1. **Core:** `node_heat` groups spans by file, and `ChangeSet::from_story_lines` builds a
   story's change set from where its lines are now.
2. **Level 3 heat:**
   - Cards and chips: a border plus a fill by how much changed.
   - Member rows: a fill plus a 2px edge.
   - A collapsed card says "+N more · M changed".
   - Namespace headers and the header say "N changed".
3. **The lens:** it counts lines per project and carries into Level 3 when zooming in from
   Level 2. There it marks the story's types and members, and gives the types that use them
   the ripple border. It starts on the first changed type.

Checked by Claude on eShopOnWeb:
- **Heat:** a one-line edit in CatalogItem.UpdateDetails gives CatalogItem an amber border
  and an amber edge on UpdateDetails only; node heat takes under 1 ms.
- **Lens:** a recorded one-line story (capture plus `record_decision` over MCP) shows
  "1 line changed" at Level 2. Zooming in lands on CatalogItem with only UpdateDetails
  marked. Frames stay under 14 ms.

### 7b. The editor ✅ built 2026-12-09 (awaiting the user's check)

Six commits (`563f5ff`, `fd9fec8`, `4c2ffb4`, `41e9350`, `44aaf47`, `495d7a7`), ADR 0026
("Built"):

1. **Refresh separation:** a re-read never replaces unsaved changes; it flags "changed on disk".
2. **Editing surface** (`editor.rs`): Enter or a click starts typing, Esc stops. Text comes
   through GPUI's input handler (IME, dead keys). Caret, selection, click / drag / double /
   triple / shift-click, scrolling that follows the caret. `ConcedeEditing` key context.
3. **Commands:** undo, redo, cut, copy, paste, select all, Tab / shift-Tab over lines; each
   has a `keymap.conf` name.
4. **Safe save:** core `save_file` (temp file + rename, stale check before and after the
   write), refused when the file changed on disk, overwrite only on the `ctrl-s` after the
   refusal. Writes in the background. Unsaved changes kept per file (tree ring, "N unsaved"),
   and a close prompt (Save all / Discard / Cancel).
5. **Code mode retired:** `c` in the Stories view opens the decision's lines in the editor.
6. Docs.

Checked by Claude on eShopOnWeb (snapshots, `type:` and `wait:` keys):
- On CatalogItem: type, undo, redo, `ctrl-s`. `git diff` shows only that line, and the
  change marks and heat follow.
- Open and save without edits, and type plus undo plus save: bytes and modified time stay
  the same.
- An outside append while edits are unsaved: the save is refused and the agent's line stays.
- In a 5,580-line file, every frame stays under 4 ms while typing.
- The close prompt: Cancel, Save all and Discard each do what they say (dialog driven by
  script).
- `c` from a recorded story lands on its line, typing.

**Done when (the user):** type in a file at Level 4 with your own keyboard, including IME
and dead keys (e.g. `´` then `e`), and save. Then judge how typing, selection and scrolling
feel, and try closing with unsaved changes.

### 7c. Editor follow-ups ✅ built 2026-12-09 (awaiting the user's check)

Five commits (`961dd39`, `b79aa13`, `43d701c`, `9f9b00e`, `4318644`), ADR 0034:

1. **Core line diffs** (`line_diff`): `diff_lines` (git `-U0` numbering), `unapply`,
   `live_marks`.
2. **Marks follow typing:** the buffer is diffed in memory against the file at the base and
   HEAD, off the UI thread. Removed lines get a red tick, and the footer counts the changes.
3. **C# colours:** tree-sitter's highlight query, in both views, re-parsed in the
   background; lines keep the colours of the same text until it's back.
4. **Find:** `ctrl-f` bar; Enter/F3 next, shift-Enter/shift-F3 previous, wrapping round;
   matches tinted; "3 of 17"; smart case; Esc keeps the match selected.
5. **Line commands:** duplicate `ctrl-shift-d`, move `alt-up`/`alt-down`, toggle comment
   `ctrl-/`, one undo step each.

Checked by Claude on eShopOnWeb (snapshots):
- Marks update in 0.1–0.2 ms on CatalogItem and about 22 ms on a 5,580-line file. After
  `ctrl-s` they match `git diff -U0` exactly, removal tick included.
- Colours on CatalogItem and the 5,580-line file; every frame while typing stays under 4 ms,
  and the background parse takes about 60 ms (debug build).
- Find: "price" finds 12 and "Price" 8; it steps both ways and wraps; Esc then typing
  replaces the match.
- Each line command undoes in one step back to an unmodified buffer.

**Done when (the user):** type in a C# file and watch the marks and colours keep up; find
something; duplicate, move and comment a few lines and undo them.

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
