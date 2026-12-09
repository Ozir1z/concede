# Status

Phase tracking for Concede. The roadmap lives in `docs/KICKOFF.md`; this file
records what is actually done and how the "done when" criteria were met.

## Roadmap (ADR 0029, 2026-12-08): close the loop first

A review of the whole plan and code found the core healthy but live presence (the heart of
the thesis) working only inside `concede run` workspaces, plus bugs that can lose run work or
disturb the agent. The single ordered list lives in `plans/close-the-loop.md`; it replaces the
"Then" lists further down this file, which stay as history.

1. ✅ Housekeeping (2026-12-08): handoff trimmed, ADR 0029, this roadmap.
2. ✅ Hardening (2026-12-08): run cleanup never loses work (`concede run --prune`), capture
   always exits 0, literal paths / no renames / unquoted paths in git output, Windows run
   paths and `claude.cmd`, inbox and reviews off the UI thread (states indexed,
   `review_many`, `current_lines`), map-load generations and change-read re-runs, one-step
   ripple. Awaiting the user's Windows and hands-on checks.
3. ✅ Run lifecycle into core (2026-12-09): `RunSession` / `follow_run` / `prune_runs`,
   `agent_run` split into stream, files, process and session; the layered layout engine
   deleted (only `redundant_edges` lived on, now in `components`).
4. ✅ Live presence for the checkout (2026-12-09, ADR 0030): `notify` watcher in core with
   classified, debounced batches and ignored paths dropped; the app re-reads the change set,
   map (keeping your place) and inbox as files land; a project pulses when change lands in
   it; `e` opens the selection in your editor. Awaiting the user's live check with Claude Code.
5. ✅ Step D: an agent from a node (2026-12-09, ADR 0031). `i` on a Level 1 project or a
   Level 3 node opens a prompt; the run starts with the node as context, in a worktree or
   the checkout, and opens live as its workspace where you were. The fake agent
   (`FakeRunner`, `concede run --fake`) really makes its edits, so it works without a model;
   Claude Code is used when on PATH. Awaiting the user's check.
6. ✅ Reads capture and blind spots (2026-12-09, ADR 0024, 0032). The capture hook records
   `Read`/`Grep` to `.concede/reads/` (git-ignored). The map shows code the agent read in
   blue, and types the change affects that it never opened in red ("N unread" on Level 1,
   a red border and "unread" on Level 3, "no recorded read" in the footer). In a run this
   comes from the run's stream; in the checkout, from the reads of the sessions behind the
   changes. Only modified lines make a type changed. Awaiting the user's check with a real
   Claude Code session.
7. ✅ 7a, Level 3 heat and a line-accurate lens (2026-12-09, ADR 0033). Level 3 shows the
   change set like Level 1: cards with a border plus a fill, member rows with an edge,
   "N changed" counts. The story lens counts lines and carries into Level 3, marking the
   story's own members and the types that use them.
   ✅ 7b, the editor (2026-12-09, ADR 0026). Enter or a click types into the file at Level 4
   (GPUI input handler, so IME works), with selection, undo/redo, clipboard and indent. A
   safe save refuses a file changed on disk. Unsaved changes are kept per file, and closing
   asks first. Code mode is gone: `c` opens a decision's lines in the editor. Awaiting the
   user's check (IME, dead keys, feel).
   ✅ 7c, editor follow-ups (2026-12-09, ADR 0034). The change marks follow typing (an
   in-memory diff against the base and HEAD, in the background). C# gets colours from
   tree-sitter, `ctrl-f` finds (F3 / shift-F3), and there are duplicate, move and
   toggle-comment line commands. Awaiting the user's check. Every step of the close-the-loop
   plan is now built.

Frozen meanwhile: new agent-team features, Level 0 polish, docs and whiteboard.

## Phase 0 — Scaffold ✅

Cargo workspace (`concede-core`, `concede-cli`, `concede-app`), a GPUI window that
opens and shows "Concede", Apache-2.0 + README + editor configs, and CI (build,
test, clippy, fmt) green on Linux, macOS and Windows.

## Phase 1 — Decision log ✅

Every AI-made change leaves a queryable "why" record in `.concede/`.

- ADRs 0005–0007 (schema/storage, `ChangeStore` via git CLI, capture via hooks + MCP).
- `concede-core`: records + validation, immutable `Store`, `Log` queries, line-drift
  mapping, and `Concede` (`record_capture`, `record_decision`, `review`, `link`, `why`).
- `concede` CLI: `log`, `why <file>[:lines]`, `inbox`, `review`, `link`, `capture`.
- `concede mcp`: MCP server (rmcp) exposing `record_decision` and `why`.
- Example Claude Code wiring in `examples/claude-code/` and `docs/capture.md`.
- A C# sample (`examples/sample-csharp/`) and setup scripts (`examples/try-it.sh`,
  `examples/try-it.ps1`) for trying the whole loop in a scratch repo.

**Done-when, verified on macOS (2026-11-24):** ran a Claude Code session (Haiku) in a
scratch copy of the sample, then `concede inbox` listed the unreviewed decision
(grouped by session) and `concede why src/Order.cs` showed the reasoning, the
rejected alternatives, and the touched line ranges mapped through later edits.

~81 tests (`cargo test --workspace`), clippy and fmt clean.

## Phase 2 — Visual mode shell ✅

`concede-app` opens a repo and lets you review a day of agent work from the
keyboard. All app logic is one file (`crates/concede-app/src/main.rs`), a thin
layer over `concede-core`, built on raw GPUI (ADR 0008).

- **ADR 0008** — re-evaluated `gpui-component`; it still rides a republished GPUI
  snapshot (a different type universe from our pinned official GPUI), so adopting
  it means replacing our GPUI. Decision: build Phase 2 on raw GPUI; revisit at the
  full code-editor stage.
- **Story inbox**: unreviewed decisions grouped by agent session, from an owned
  `AppData` snapshot (the view can't borrow from `Log`).
- **Detail pane**: selecting a decision shows task, reasoning, rejected
  alternatives, and each touched file's current code with the changed lines
  highlighted (ranges via `why`). Draggable scrollbars: vertical on both panes,
  horizontal per code block.
- **Keyboard-first + review + keymap**: arrows/`j`/`k` move, Enter/Esc (or `l`/`h`)
  switch panes, Shift-A/Shift-R (or `a`/`r`) approve/reject via the core `review`
  API. Keymap config at `$CONCEDE_KEYS` or `~/.config/concede/keymap.conf`.
- **Code mode (ADR 0009)**: `c` opens the selected decision's file in a basic
  editable view (caret on its first changed line); ⌘S/Ctrl-S saves to disk, Esc
  discards and returns to the exact same spot. Editing is a pure, unit-tested
  `EditBuffer`; a `ConcedeCode` key context stops visual-mode binds firing while
  typing.
- **Frame-time instrumentation (ADR 0010)**: times each `render` build and warns
  on stderr when it exceeds the 16 ms budget (throttled); `CONCEDE_FRAME_TRACE=1`
  logs every frame, `CONCEDE_FRAME_BUDGET_MS` tunes the threshold.

**Done-when, verified on macOS (2026-11-24):** reviewed, approved/rejected and
edited decisions in the sample repo entirely from the keyboard; with
`CONCEDE_FRAME_TRACE=1`, render builds measured ~0.2–1.5 ms, well under the 16 ms
budget — it feels instant.

~93 tests (`cargo test --workspace`), clippy and fmt clean.

Deferred to a later phase (noted in the ADRs): a real code editor (LSP +
tree-sitter), text selection/IME/mouse-caret and horizontal scroll in code mode,
file cycling for multi-file decisions, logging human edits as decisions, and
moving the synchronous log/file reads off the UI thread with file-watching.

## Phase 3 — Change Stories ✅

AI output is grouped by **intent**, not just session, and reviewed a story at a
time (VISION pillar 3). See `docs/KICKOFF.md` "Later" / VISION.

- **Model (ADR 0011)**: `Decision` gains an optional `intent` label (additive,
  schema stays v1); `Log::stories()` groups decisions by recorded intent, falling
  back to session then ungrouped — decisions sharing an intent group across
  sessions. Each story carries its touched-file union and aggregate review state
  (`StoryReview`/`StoryStatus`), ordered by earliest-touch. Dependency ordering,
  boilerplate-collapsing and criticality highlighting are deferred (need code
  facts / later engines).
- **Capture**: `concede log --intent`, the same field in `log --stdin` JSON, and an
  optional `intent` on the MCP `record_decision` tool.
- **CLI**: `concede stories [--json]` — stories with status, decisions and files.
- **App**: the inbox is grouped into stories (intent / session fallback) with a
  status chip; **whole-story approve/reject** (`⇧A`/`⇧R` in vim, `⌃A`/`⌃R` in the
  default keymap) reviews every unreviewed decision in the selected story at once.
  Per-decision review, detail and code mode are unchanged.

**Done-when, verified on macOS (2026-11-24):** in the sample repo, a decision
tagged `--intent order-validation` forms its own story in both `concede stories`
and the app, while untagged work falls back to session groups; approving part of a
story shows a `N of M reviewed` status.

~96 tests (`cargo test --workspace`), clippy and fmt clean.

## Phase 4 — Code Map ⏳ (in progress)

Decided after a step-back review (ADR 0012): the app so far is a strong *reviewer*
but not yet the *navigator* the vision calls for — the home is a list, not a map.
Phase 4 builds **pillar 2, the Code Map**, to fix the first impression and make
Concede feel like a place you work, not a PR queue.

Direction (full plan in `plans/prompts/start-phase-4-code-map.md`, decision in
ADR 0012):

- **Existing codebases first**: opening a repo does an initial read and builds a
  structure map (modules → types → members) via **tree-sitter** (C# first), with
  changed areas glowing from the decision log + git change heat we already have,
  and one-key zoom from a node into its code (Esc zooms back to the same spot).
- **New-project wizard (pillar 1) is deferred** — nothing to map yet.
- Still on **raw GPUI** (ADR 0008); tree-sitter is a parsing lib, not a GPUI type.
- Criticality, version-control-by-story and the agent loop remain on the roadmap
  after the map (ADR 0012).

Progress:

- **Step 1 — structure index (core) ✅** (ADR 0013): `CodeMap` built with tree-sitter
  (`tree-sitter` 0.27 + `tree-sitter-c-sharp` 0.24): namespaces → types → members with
  file + line spans, namespaces and partial types merged across files, deterministic
  order, syntax errors mapped partly. Files come from the new `ChangeStore::files()`
  (tracked + untracked, not ignored). `concede map [--json]` prints it.
- **Step 2 — map rendering (the new home) ✅** (ADR 0014): the map is the app's home —
  namespaces as regions, types as cards, members as rows; read on a background task;
  tree navigation (`j/k` sibling, `l` into, `h` out; arrows too) via `CodeMap::step`;
  `v` toggles to the story inbox; semantic zoom keeps big maps in budget.

**Re-planned 2026-11-29 (ADR 0015, VISION amended):** zoom levels are levels of thinking
(0 Portfolio · 1 Architecture · 2 Story · 3 Structure · 4 Code). The step 2 cards are
Level 3; the home becomes Level 1, Architecture. Reference codebase: eShopOnWeb in
`scratch/eshop` (MIT, git-ignored). Remaining steps:

- Step 3 — reference codebase with real agent stories + tree-sitter reference index
  (edges); `j`/`k` in the default keymap ⏳
  - ✅ edges (ADR 0016): type-level `Edge`s with stable node ids, resolved by scope and
    `using`s; `concede uses <Type>`. On eShopOnWeb: 478 edges, project roll-up matches
    the declared clean architecture with no false cross-project edges.
  - ✅ `j`/`k` in the default keymap.
  - ✅ `scratch/eshop` set up for capture (hooks + MCP pointing at `target/debug/concede`).
  - ⏳ real agent stories on eShopOnWeb (user runs the Claude Code sessions).
- Step 4 — architecture level (components from `.csproj`, dependency arrows) as home;
  per-repo `Workspace` refactor ✅ (ADR 0019)
  - ✅ 4a components model (core): `ComponentMap` from `.csproj` (quick-xml), types assigned
    by longest dir-prefix, type edges rolled up into component deps marked
    Declared / Transitive / Undeclared / DeclaredUnused; `concede components [--json]`.
    On eShopOnWeb every former "undeclared" use is transitive (allowed by MSBuild).
  - ✅ 4b layered layout engine (core): pure, deterministic, reusable (ADR 0018) — longest
    -path layering, cycle breaking, barycenter ordering, lanes for long edges (they pass
    between boxes), `route_edges` (ports spread per box side).
  - ✅ 4c fact-provider seam (core, ADR 0017): `FactProvider`/`Facts`, `StructureFacts` as
    the first provider.
  - ✅ 4d `Workspace` refactor (app): per-repo state out of `ConcedeRoot`.
  - ✅ 4e architecture view (app, `arch_view.rs`): Level 1 is home; boxes + arrows in one
    canvas; j/k select, Enter/double-click zoom into the project's Level 3, Esc at its top
    zooms back out to the same project. Verified on eShopOnWeb (~95 ms read, ~0.1 ms
    frames); repos without projects open on Level 3. ⏳ user's first-impression check.
- **Design round + level templates ✅** (ADR 0020), after the user found Level 1 "a bit
  chaotic": a screenshot loop (`CONCEDE_SNAPSHOT`, `examples/snapshot.sh` in an invisible
  nested KWin) and synthetic shapes (`examples/setup-shapes.py`) drove the iterations.
  - Level 1 draws the declared skeleton plus undeclared uses (eShopOnWeb: 6 arrows, not
    23); implied/transitive edges on select; test projects collapse into a *Tests* box in
    its own row; layers from structure only (`layout_with`, `sink_sources`); one entry and
    one exit per box; two-line .NET labels.
  - Templates: Level 0 portfolio card (with an architecture thumbnail; Esc at the top of
    Level 1), Level 2 story lens (`s`: touched projects glow, dependents marked "may be
    affected"; `CONCEDE_FIXTURES=1` for labelled examples), Level 4 read-only code (Enter
    on a type or member in Level 3).
  - Level bar (all five levels, current lit, click to jump; place on the right) and mouse
    parity: double-click = Enter everywhere, a class or member opens its code, canvas
    click clears, mouse back = Esc. Enter on a type or member opens its code too (a new
    `Open` action, keymap name `open`); `l`/→ still step into a type's members.
  - ⏳ the user's hands-on check of the whole zoom path (mouse included: clicks can't be
    driven in the snapshot session).
- Step 5 — change heat + story lens at every level, ripple along edges ⏳
  - ✅ 5a (core, ADR 0021): `change_set` — a `ChangeSet` projects onto nodes (heat
    aggregates member → type → namespace) and components, through the fact seam
    (`ChangeFacts`); `Concede::working_change_set()` from git working tree vs HEAD.
  - ⏳ 5b (app): render heat at every level (tint, unreviewed distinct), rewire the Level 2
    lens onto the core projection and carry it into Level 3, drill to the diff. GUI step.
    - ✅ Level 1 heat: `ChangeHeat` (component + node roll-up) built on the map's background
      task from `working_change_set()`; `heat.rs` tints each box (border = changed, fill
      intensity = how much, amber = unreviewed); the change spine gets its own slim line in
      the Level 1 bar. Suppressed under the story lens (the lens owns the colour).
    - ✅ Perf: `ChangeStore::working_tree_changes` gets the whole working tree in **one**
      `git diff -U0 HEAD` (+ untracked files read directly) instead of ~4–5 git spawns per
      file. eShop load dropped from ~5 s to ~30 ms, and it no longer writes a blob per file.
    - ✅ Loading screen: a pixel flame (squares blink independently) over a line that cycles
      every 3 s, so an empty architecture never shows while the map reads. `CONCEDE_SLOW_LOAD=ms`
      holds it for design iteration.
    - ⏳ Level 3 tint + Level 4 change spans (next), then rewire the story lens onto the core
      projection (its own mini-design: story → recorded hunks → current lines via `linemap`).
  - ⏳ 5c: ripple heat along edges to dependents and tests.
  - ⏸ The rest of 5b and 5c are paused for the "IDE you can work in" phase (ADR 0022).
- Step 6 — zoom to code (Level 4; read-only template exists)

**"IDE you can work in" phase (ADR 0022, 2026-12-01)** — after the first hands-on session
on a real work solution (Windows): "it feels like an overview of code; it needs to feel like
you can get to work." Order:

- ⏳ **A.** Built, awaiting the user's hands-on check on Windows:
  - Core: `ChangeStore::branch_base` (merge-base with `origin/HEAD`'s target, else
    `origin/main`, `origin/master`, `main`, `master`), `Concede::branch_change_set` →
    `BranchChanges { base: ChangeBase, changes }`, `Concede::file_diff` (hunks + removed text,
    `parse_diff_hunks`). Tested with temp repos (branch off main, commit, edit).
  - App: Level 1 heat from the branch; the bar's change line names the base and opens the
    Changes list (`g`, `changes.rs`, grouped by component); Level 4 (`code_level.rs`) draws
    the diff inline (amber gutter for added/changed, ghost rows for removed), `n`/`p` step
    through changes, read on a background task; Esc returns to where Level 4 was opened.
  - Tested by Claude on the user's real solutions (Windows screenshots via
    `examples/snapshot.ps1`). Findings, all fixed:
    - **Two layers.** On a branch 214 files ahead of master, 6 uncommitted files were lost.
      Now uncommitted work is loud and branch commits quiet (same amber, a third of the
      tint), `u` toggles "uncommitted only", the Changes list has an Uncommitted section
      first, Level 4 marks uncommitted lines loud. `BranchChanges` carries `uncommitted`
      and `head`.
    - **Load time 15 s → ~1.7 s** on a 2,700-file solution: skip generated code (Roslyn
      convention; 261 EF migration designers were ~10 s), parallel parse with an in-order
      merge (byte-identical), one file listing for structure + components, and the map no
      longer waits for git (heat fades in; each git spawn is 100–200 ms on this laptop).
    - Readable secondary text on tinted boxes.
  - Still open (user feedback, end of 2026-12-01): Level 1 doesn't fit 39 projects and has
    no horizontal scroll, so the box with uncommitted work can sit off screen; opening code
    at Level 4 takes 1–2 s (must be instant); the change set still takes 2–6 s in-app on
    Windows; the look "isn't quite there yet".
  - **Performance pass done 2026-12-02:** code opens in ~2 ms (hunks kept in memory, only
    visible rows drawn), change set 0.9–1.4 s, Changes list within budget, horizontal
    scrollbar, frame timer covers layout and paint. Open: first Level 3 frame of a big
    project is 17–23 ms in release; change set target under 1 s missed. Details in
    `plans/prompts/CONTINUE.md`.
  - **Scripted driving done 2026-12-02:** `keys=` snapshot token and posted mouse drags
    (`examples/snapshot.ps1 -Drag`). Found and fixed: the top row of a too tall map out of
    reach, scrollbar drags resetting the other axis and the selection, stuck drags.
  - **Grouped map step 1 done 2026-12-03:** rule-based groups in core, printed by
    `concede components`; `MSTest.Sdk` projects count as tests.
    Level 1 draws them as equal-width cards with one-line rows, tags for what changed and
    how projects relate to the selected one, and a details panel, as in the approved mockup;
    dependency lines are off until `d`.
  - **Solution tree on Level 4 done 2026-12-03 (ADR 0025):** groups, projects, folders and
    files beside the code, with change marks; follows the open file. `ctrl-b` reaches it from any level.
  - **"Show only this task" done 2026-12-03** (`t`).
  - **Editor (step C) started 2026-12-04 (ADR 0026, `plans/editor.md`).** Step 1 done: the
    text buffer in core (`concede_core::text_buffer`), byte-exact round trips, undo grouping,
    moves, auto-indent, find. Paused after step 1 for the agent team.
  - **Agent team proof of concept (ADR 0027, `plans/agent-team.md`), started 2026-12-04:**
    optional sub-agents (presets solo/pair/team or custom roles, model and count per role),
    Claude Code orchestrates, Concede shows the live tree. Steps 0-3 done 2026-12-05:
    `concede run "<task>"` (worktree + branch per run, live view, summary, `--dry-run`,
    `--replay`, `--init`), tested live on a scratch repo. Step 4 done the same day: the app
    follows the newest run (panel + agent-coloured dots on Level 1, `w`). Proof of concept
    complete; guide in `docs/agent-team.md`. 2026-12-05: sub-agents record their own
    decisions, runs commit the decision files, and the decision-log text asks for a short
    rationale (fixed a haiku safeguard error). Clickable panel the same day: expand an
    agent (task, files with +/−, refusals, report, steps); click a file to open the run's
    version with its diff at Level 4 (worktree, or branch once removed). Then ADR 0028
    (runs are change sets on every level, `plans/run-overlay.md`): all 6 steps done (2026-12-06): `o` views
    the newest run as a read-only workspace with every level showing its work, agent
    colours on Levels 1/3/4 and the Changes list, click an agent or `]`/`[` to focus the
    map on it, a run is one story, and the panel is a slim legend. Three follow-ups done
    2026-12-07: `.concede/` bookkeeping stays out of the change set; the agent palette (app +
    CLI) skips the amber band so a coder's dot isn't read as change heat; and a committed run
    no longer reads as uncommitted in a live view (a `committed` stream line makes the app
    re-read). Editor step 2a done (2026-12-07: `TextBuffer` UTF-16 offsets, tab column
    helpers, line-change journal); step 2b parked half-done on the local branch
    `wip/editor-2b`. 2026-12-08: a full review of the plan and the code set a new order
    (ADR 0029, see "Roadmap" below).
- **D.** Run an agent from a node: in-context prompt → Claude Code headless → live heat and
  decision-log capture (live presence v1).
- **LLM-structured repos (ADR 0023):** after the fake agent, a one-off headless run proposes
  a checked-in structure file (groups, layers, names) plus conventions, notes and agent
  skills; loading only reads it, the rule-based map stays the baseline, proposals are
  reviewed and validated, drift is flagged. Connecting a model must be near-zero effort:
  auto-detect an installed Claude Code, else one setup screen; keys in the OS credential
  store (ADR 0023 §7, designed into step D's agent interface).
- **C.** A real editor at Level 4: selection, undo/redo, tree-sitter highlighting, save
  (ADR 0026; typing, commands and safe save built 2026-12-09 in close-the-loop 7b; live
  marks, C# highlighting, find and line commands in 7c, ADR 0034).
- **B.** Context panel: the solution tree is there; the Changes list moves into it.

Windows verified 2026-12-01: build, tests, clippy and fmt pass with VS 2026 + "Desktop
development with C++" and rustup.

**Vision round (ADR 0021, 2026-11-30):** the thesis is agency + visual + real time + no
context switch. New: **live presence** (pillar 10 — a model's work on the map in real time
off the hook stream), **Level 1 as a lens** (project / domain / layer), the **change set as
the spine** across levels, **in-context AI with no mascot**, and lean **external-tracker
stories**. The prototype path pulls live presence ahead of the contract.

Then: live presence v1 (watch an agent edit live; then multi-agent colours → Level 0), then
Phase 5 Architecture Contract (with domains + conventions), Phase 6 Findings, Phase 7
Workspaces and mission control, then Extensions (MCP-client extensions, external-tracker
stories, outside actions governed and logged; ADR 0017). See ADR 0015, 0021.

Docs and whiteboard (ADR 0018): coding conventions join the contract (Phase 5); docs
become map nodes (early, after Phase 4); a whiteboard on the map's canvas, promotable to
the contract, with Mermaid interop (after Phase 5).

To continue on any machine: `plans/prompts/CONTINUE.md` (always the latest handoff);
test data via `examples/setup-eshop.sh` and `examples/try-it.sh`.

Design constraints applying now: the step 4 canvas and layered layout are a reusable
engine (ADR 0018). From ADR 0017: map overlays (structure, heat, edges) go
through a fact-provider interface in core keyed by stable node ids, so first-party
features are the first extensions.
