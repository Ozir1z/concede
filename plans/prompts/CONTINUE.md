# Continue Concede (always the latest handoff)

This file is the **current** handoff prompt, updated and committed at the end of every step.
After `git pull` on any machine, paste everything below the line into Claude Code at the repo
root. History: older prompts in this folder (the full pre-review handoff is
`continue-2026-12-08-before-review.md`).

*Last updated: 2026-12-09 (step 7a built).*

## Where we are

- **Review done (2026-12-08), course set by ADR 0029: close the loop first.** Roadmap and
  details: `plans/close-the-loop.md` (the single ordered list; finish or drop a step before
  starting the next). Review: https://claude.ai/artifact/1QANaJpLaqAtbJYgiQypet (private).
- Steps 1 (housekeeping), 2 (hardening), 3 (run lifecycle into core), 4 (live presence
  for the checkout: watcher, live re-reads, pulse, `e` key; ADR 0030), 5 (an agent from a
  node: `i` prompt, `MapRun`, a fake agent that really edits; ADR 0031) and 6 (reads capture
  and blind spots: blue read, red "unread"; ADR 0032) and 7a (Level 3 heat, a line-accurate
  story lens that carries into Level 3; ADR 0033) done 2026-12-08/09; details in the plan.
  **Next: step 7b, the editor from `wip/editor-2b`** (design notes below; first separate
  "refresh the marks" from "replace the view" in `refresh_code`). Write its plan and wait for
  the user's OK. Steps 4 to 6 each end with the user's own check below.
- Waiting on the user:
  - a Windows check of run paths / `claude.cmd`;
  - a hands-on check of approve/reject in the Stories view and the startup inbox read;
  - **step 4's live check**: Claude Code edits `scratch/eshop` from a terminal while the app
    is open and the map should follow; also try `e` with a real editor and judge the pulse;
  - **step 5's check**: on a node press `i`, type, Enter. Try the fake agent, then Claude
    Code (Tab), which Claude didn't try because it spends tokens.
  - **step 6's check**: update the hook matcher to `Edit|Write|MultiEdit|NotebookEdit|Read|Grep`
    (`docs/capture.md`), let Claude Code change something in `scratch/eshop`, and see its
    reads in blue and the users it never opened in red.
- User decisions 2026-12-08: keep the order; `notify` crate OK for file watching; add the `e`
  "open in your editor" key; agent team frozen; `d` stays (off by default); `t` marks only
  direct dependents as "may be affected".
- User 2026-12-09: key choices can change later; **keys must stay configurable**: every new
  action gets a name in `keymap.conf` (`bind <name> = <key>`, see `load_key_config`).
- Built so far (all on `main`): decision log + CLI + MCP; story inbox and review; Code Map
  levels 0–4 (grouped Level 1, Level 3 cards, read-only Level 4 with inline diff); branch +
  uncommitted change layers, Changes list, solution tree, "show only this task"; agent team
  (`concede run`, ADR 0027) and runs as read-only workspaces with agent colours (ADR 0028);
  editor groundwork (`TextBuffer`, steps 1 and 2a, ADR 0026).
- Parked: editor step 2b on branch `wip/editor-2b` (on origin too; doesn't build). Resume at
  roadmap step 7; its design notes are below.
- Tests ~350 green (280 core), clippy and fmt clean.
- Across machines `main` has been force-pushed before; check `git log main..origin/main` and
  back before resetting.

**Privacy (user, 2026-12-03): publish nothing from the user's work.** No employer, client,
product, project, file, branch or person names from the work repos in code, tests, docs, commit
messages or screenshots; use made-up names (`Acme`). Check the commits before any push.

**When the user says "where are we at" or "let's go":** say in a few lines what's done, what's
next and anything open, then start on the next step of `plans/close-the-loop.md`.

---

We're building **Concede**, a free, open-source, native IDE for AI-augmented coding, in Rust
with GPUI. Read first, in order: `CLAUDE.md` (rules, commands), `docs/VISION.md` (the source of
truth), `plans/close-the-loop.md` (the roadmap), `docs/STATUS.md`, and the ADRs in
`docs/decisions/` that the current step touches (0029 sets the order; 0021 is the thesis).

## The point

AI writes most of the code; with agents running, people stop reading it and lose the
architecture and their *presence*: prompt → spinner → a pile of files. Concede makes coding a
**continuous visual act with agency in front**: **agency**, **visual**, **real time**, **no
context switch** (ADR 0021). The map and live presence *are* the product; everything else
earns its place by feeding that loop. Zoom levels are levels of thinking (0 Portfolio,
1 Architecture, 2 Story, 3 Structure, 4 Code).

## Things to know before touching the code

- **Performance (Windows work laptop):** a git process start costs 120+ ms and starts queue;
  `let_git_start` holds bulk reads (Windows only, ≤1 s) until pending starts are through.
  Change set 0.9–1.4 s on the big work repos (target <1 s missed); first Level 3 frame of a
  400+ type project 17–23 ms in release (fix: draw only chips in view). Anything over 16 ms on
  the UI thread is a bug; `CONCEDE_FRAME_TRACE=1` logs frames and read times.
- `BranchDiffs` keeps both layers' hunks; `is_stale` triggers one change-set re-read when an
  opened file is newer. The checkout is watched (`concede_core::watch`, app `live.rs`): edits
  re-read the change set, added/removed files the map (place kept by name), records the inbox.
  A `.cs` content edit doesn't re-read the map (by design for now, ADR 0030).
- Agents from the map (`intent.rs`, core `agent_run::{target, fake}`): `MapRun` runs on a
  thread of its own and reports over a std channel drained by the live tick. The run opens
  as its workspace once the team watch has read it. `CONCEDE_AGENT=fake|claude`,
  `CONCEDE_FAKE_PACE=<ms>`. A snapshot closing the app mid-run kills the run, so give
  `-Settle` enough time.
- Reads and blind spots (core `reads`, `blind_spots`; app `sight.rs`): reads load in the
  background, the blind spots are worked out on the UI thread after each heat or team update
  (<1 ms). Only modified/removed lines make a type changed (`modified_ranges`). Limits in
  ADR 0032 (type-level, branch layer counts in the checkout).
- Level 3 heat (`map_view` `node_heat`, `heat_fill`, `heat_edge`) and the lens at Level 3
  (`levels::LensNodes`, `ws.lens_nodes`, set by `story_zoom_in`) share one rule: the lens
  replaces the change heat while it's on.
- To record a story in a scratch clone without a model: an edit, `concede capture` with an
  Edit payload, then `record_decision` over `concede mcp` stdio (JSON-RPC). Clean up
  `.concede/captures` and `.concede/decisions` afterwards.
- Known wording bug: the Level 1 bar says "across 0 components" when no changed file belongs to
  a project.
- **Driving the app from a script:** `keys=j,j,u,n` snapshot token presses keys through the
  app's dispatch (review/code keys really write: scratch clones only);
  `examples/snapshot.ps1 ... -Drag x1,y1,x2,y2` posts mouse drags (Windows); `-Settle N`
  keeps the app open N s after `keys=` so a live edit can land (start the edit when the log
  says `keys done`); run several args via `pwsh -Command`. Don't hand the user checks Claude can do itself.
- **The user's real repos** are in `C:\dev` on the Windows laptop. Browsing in place is fine
  (read-only); agent sessions go on clones in `scratch/` or a branch with `.concede/` in
  `.git/info/exclude`.
- **Real agent stories on eShopOnWeb** were never collected: worth doing with step 5's `i`
  and Claude Code (it would also check step 6 for real).
- The `select=` snapshot token doesn't apply in a run's view (`viewrun`): use `keys=j,j,enter`.
  The snapshot uses the built `target/debug` app, so run `cargo build -p concede-app` first.
- **Bash tool on this Windows machine:** backslashes in a heredoc'd Python arrive halved
  (a written `\\n` becomes a real newline), so string escapes break. Write such files with the Write/Edit tools, or use
  `chr(92)` in the script.

## Setting up on a fresh machine

- **Toolchain:** rustup, pinned by `rust-toolchain.toml`. If the Bash tool can't find `cargo`,
  prefix `export PATH=$HOME/.cargo/bin:$PATH` (Windows: `$USERPROFILE/.cargo/bin`; long
  heredocs fail there, write a script to `scratch/`).
- **Windows:** Visual Studio or Build Tools with "Desktop development with C++", then
  `winget install Rustlang.Rustup`. **macOS:** Apple's Metal Toolchain. **Linux:** GPUI's
  libraries (apt list in `.github/workflows/ci.yml`).
- **Test data** (`scratch/` is git-ignored): `examples/setup-eshop.sh` (eShopOnWeb, pinned,
  hook + MCP config) and `examples/try-it.sh` (small C# sample).
- **Run:** `cargo run -p concede-app -- <repo>`.
- **Screenshots:** Windows `./examples/snapshot.ps1 <repo> scratch/shot.png "<tokens>"`;
  Linux/KDE `examples/snapshot.sh` in a private invisible KWin session (synthetic shapes via
  `examples/setup-shapes.py`). Never screenshot the user's real desktop. On macOS the user runs
  the app and reports.

## GPUI gotchas (pinned Zed rev c016f436): don't rediscover these

- Scrollable elements need `.id(...)` before `overflow_*_scroll`.
- Scroll geometry is known only after a layout (`ScrollHandle` reads the previous frame); the
  view draws one extra "primed" frame. A `cx.notify()` during a draw is dropped: use
  `cx.on_next_frame`.
- `uniform_list` draws only the rows in view; rows need `w_full()`.
- Don't recreate a `ScrollHandle` under the same element id; reuse it and `set_offset`.
- Keyboard = `actions!` + `KeyBinding` under a key context, `on_action` on a `track_focus`'d
  root.
- No per-side border colour; `Pixels` wraps a private f32 (`f32::from(p)`).
- Background work: `cx.spawn(async move |this, cx| …)` awaiting
  `cx.background_executor().spawn(…)`; `this` is weak, `update` fails harmlessly. Tag results
  with a workspace id / generation and drop stale ones.
- Laid-out bounds: a `canvas(prepaint, paint)` child; prepaint gets the final bounds.
- Big maps: keep element counts bounded (semantic zoom, ADR 0014).
- Looping animation: `with_animation(id, Animation::new(dur).repeat().with_max_fps(n), …)`
  re-renders the whole app while visible: transient UI only (see `flame_loading`).
- Never copy code from the Zed editor (GPL-3.0). GPUI's `examples/input.rs` is Apache-2.0
  (fine as an API reference).

## Editor step 2b design (parked on `wip/editor-2b`, resume at roadmap step 7)

- Monospace geometry: caret/selection x = `visual_column * cell width` (cell measured by shaping
  "0" in `MONO_FONT`), no per-row shaping for hit-testing.
- Editing view draws buffer lines only (no ghost rows); marks shown while unmodified; rows built
  with `cx.processor` reading the `TextBuffer` in `CodeView`.
- `impl EntityInputHandler for ConcedeRoot` in a new `editor.rs`, registered each frame from a
  `canvas` over the code area via `window.handle_input`; UTF-16 offsets from `TextBuffer`.
- Root key context `ConcedeEditing` while editing, code area `Editor`; Enter or a click starts
  editing, Esc stops. Vertical scroll-follow first, horizontal later.
- **First** separate "refresh the marks" from "replace the view" in `refresh_code`
  (`main.rs`), or a change-set refresh (every 2 s in a live run) overwrites unsaved edits. A
  refresh must never reload over a modified buffer.

## Working rules (short; full list in CLAUDE.md)

- Plan first, wait for the user's OK per step. Small commits; brief Rust notes for the user
  (senior .NET dev, newer to Rust) in commit messages or ADRs.
- Never push, merge or rebase unless the user says so. Ask before adding a dependency
  (`notify` is approved).
- Record design decisions as ADRs. `cargo clippy` and `cargo fmt` before each commit.
- **At the end of each step, update this file, `plans/close-the-loop.md` and
  `docs/STATUS.md`, and commit them.**
