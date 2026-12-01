# Continue Concede (always the latest handoff)

This file is the **current** handoff prompt. It is updated at the end of every step and
committed, so after `git pull` on any machine you can paste everything below the line into
Claude Code at the repo root and carry on. Older prompts in this folder are history.

*Last updated: 2026-11-30, after a vision round (ADR 0021) and Phase 4 step 5a (the
change-set core). Next: step 5b — render change heat at every level and rewire the story
lens onto the core projection (a GUI step; build with the app running). Then live presence.*

---

We're building **Concede**, a free, open-source, native IDE for AI-augmented coding, in Rust
with GPUI. Read these first, in this order; they are the source of truth:

1. `CLAUDE.md`: commands, layout and working rules (follow them).
2. `docs/VISION.md`: goals, principles, interaction model (zoom levels), the ten pillars,
   docs and whiteboard, mission control, extensions. **Amended 2026-11-30 (ADR 0021).**
3. `docs/STATUS.md`: what's done per phase and the re-planned roadmap.
4. `docs/decisions/`: ADRs 0001–0021. Most relevant now: **0021** (real-time agency: live
   presence, Level 1 as a lens, the change set as the spine, AI without a mascot), **0015**
   (zoom levels, contract, findings, workspaces), **0016** (type-level edges), **0017**
   (extensions: facts on nodes, MCP-first), **0018** (conventions, docs, whiteboard),
   **0019** (architecture level + layout engine) and **0020** (readable Level 1, level
   templates, the snapshot loop).

## The point

AI writes most of the code now; with two or three agents running, people stop reading it
and lose the architecture, the art of problem solving — and their *presence*: the loop is
prompt → spinner → a pile of files you never watched take shape. Concede turns coding back
into a **continuous visual act with agency in front**. The thesis, now the knife that keeps
scope honest (ADR 0021), is four things at once: **agency** (human decides and steers),
**visual** (a place you navigate, not a wall of diff text), **real time** (you watch the
work happen), and **no context switch** (model and code in one surface, never a terminal
beside it).

Zoom levels are levels of thinking (0 Portfolio, 1 Architecture, 2 Story, 3 Structure, 4
Code); the human decides at 0–2, agents work at 4. Two things anchor the product: the
**decision log** (which intent produced which change, recorded at write time) and **live
presence** (a model's work shows on the map in real time off the hook stream — pillar 10,
the "oh wow"). The map and live presence *are* the product; everything else earns its place
by feeding that loop.

## Where we are (all on `main`)

- Phases 0–3 done: decision log (core + CLI + MCP), GPUI shell with story inbox and
  keyboard-first review, basic code mode, change stories.
- Phase 4 (Code Map), done so far:
  - Step 1: `CodeMap` structure index with tree-sitter (C#), `concede map [--json]`.
  - Step 2: the map view (namespaces → type cards → member rows), read on a background
    task, tree navigation, `v` toggles Map ⇄ Stories, semantic zoom for big maps. Per
    ADR 0015 this is **Level 3**, not the home.
  - Step 3: type-level edges resolved by scope and `using`s (`CodeMap::edges`, stable node
    ids), `concede uses <Type>`. On eShopOnWeb the project roll-up matches the declared
    clean architecture with no false cross-project edges. `j`/`k` work in both keymaps.
  - Step 4: **Level 1 is home** (`arch_view.rs`). Components from `.csproj`
    (`concede components`) with Declared / Transitive / Undeclared / DeclaredUnused deps;
    the layered layout engine in core (lanes for long edges, `route_edges`); the fact seam;
    per-repo state in `Workspace` (`workspace.rs`, with `ZoomLevel`). j/k select a project,
    Enter/double-click zooms into its Level 3 cards, Esc at the top zooms back out.
  - Design round (ADR 0020): Level 1 draws the declared skeleton + undeclared uses, tests
    in one *Tests* box, layers from structure only, merged ports, two-line labels.
    Templates: Level 0 portfolio (`levels.rs`; Esc at the top of Level 1), Level 2 story
    lens (`s`), Level 4 read-only code. A level bar under the header shows where you
    are and jumps on click; double-click = Enter everywhere; on Level 3 Enter or
    double-click on a class or member opens its code (`l`/→ still step into members);
    mouse back = Esc.
  - **Step 5a done (ADR 0021): the change-set core** (`concede_core::change_set`). A
    `ChangeSet` of changed line-spans projects onto `CodeMap` nodes by line overlap (heat
    aggregates member → type → namespace) and onto components by file ownership, both
    through the fact seam (`ChangeFacts` is a `FactProvider`; keys `FACT_CHANGED_LINES`,
    `FACT_UNREVIEWED`). `Concede::working_change_set()` builds one from git working-tree vs
    HEAD (current lines, unreviewed, no story). Unit + end-to-end tested. **Not yet rendered
    or wired into the app — that's 5b.**
- Vision round (ADR 0021): live presence is pillar 10; Level 1 becomes a *lens* (project /
  domain / layer); the change set is the spine across levels; AI is in-context at every level
  with no mascot; external-tracker (Jira/DevOps) stories via an MCP extension, lean.
- Tests green (`cargo test --workspace`: ~123 core), clippy and fmt clean.

## Open items from the user

- **Hands-on check of the zoom path** (user): `CONCEDE_FIXTURES=1 cargo run -p
  concede-app -- scratch/eshop`. Esc → portfolio, Enter → architecture, `s` → story lens,
  Enter → structure, Enter on a class or member → code; click the level bar to jump, and
  try the mouse (double-click, canvas click, back button), which the snapshot session
  can't drive. Ask what they think before polishing.
- **Real agent stories on eShopOnWeb** (user runs these; not done yet as of 2026-11-30,
  `scratch/eshop` on the Linux box was freshly recreated for it): run 2–3 Claude Code
  sessions in `scratch/eshop` (e.g. order cancellation; stock per catalog item; a discount
  code) with `target/debug` on PATH, then check `concede stories` / `concede inbox`. Ask
  the user how it went; fix capture problems first. Step 5 needs these stories.

## Next: Phase 4 step 5b — render change heat at every level

**This is a GUI step: build it with the app running (the user can launch it) and show a
screenshot early; the user cares about the first impression.** Show a plan and wait for the
user's OK before writing code. The core is already done (5a); 5b only renders it and rewires
the lens. Proposal the user has seen (keep heat subtle to start):

- **Heat as always-on tint, not new boxes.** Changed components/types/members glow in
  proportion to `FACT_CHANGED_LINES`; **unreviewed** change reads in a distinct hue (amber)
  from reviewed (cooler). Build `ChangeFacts` from `Concede::working_change_set()` on the
  background task beside the map; read values through `Facts` (ADR 0017), exactly as the
  structure overlay does.
- **Level 1 and Level 3:** tint the boxes/rows that changed; the summary line says
  "N changed across M components."
- **Rewire the story lens** (`ArchModel::lens` in `arch_view.rs`, `levels.rs`): it's
  currently component-level and file-count based — move it onto the core projection so it's
  line-accurate and works at Level 3 too. Then build a *story-attributed* change set from
  the full log (map recorded hunks → current lines via the `why`/`linemap` machinery, tag
  each span with its story + review state) so the lens and heat share one source.
- **Drill-down:** selecting a hot node already opens its code (Level 4, ADR 0020); highlight
  the change spans there.
- Keep it cheap: compute in the background with the map; the canvas already paints arrows
  from precomputed routes. Anything over 16 ms on the UI thread is a bug.

Then **5c:** ripple heat along edges to dependents and tests at every level (generalise the
lens's existing ripple).

## After step 5: live presence (the "oh wow"), pulled forward

Per ADR 0021 the prototype path now puts **live presence before the contract**:

- **Live presence v1:** turn the capture path into a **watched event bus** — the app
  file-watches `.concede/` and the worktree (the Phase 2 file-watching deferral), rebuilds
  the change set incrementally, and animates the heat from step 5 as edits land. Then give
  each concurrent agent its own colour → Level 0 mission control.
- Then **Level 1 lenses** (the layer lens is nearly free; the domain lens needs declared
  domains, so it rides in with the contract), **Phase 5** Architecture Contract (with
  domains + conventions) and **Phase 6** Findings, then **Extensions** (external-tracker
  stories + the in-context AI model client live here), docs and whiteboard (ADRs 0015–0018).

Possible polish (only if the user asks): fit-to-window / semantic zoom for 50+ projects,
expanding the Tests box, Level 3 restyle to match Level 1, keyboard spatial navigation.

## Setting up on a fresh machine

- **Toolchain:** rustup, pinned by `rust-toolchain.toml`. If the Bash tool can't find
  `cargo`, prefix commands with `export PATH=$HOME/.cargo/bin:$PATH` (it runs a non-login
  shell).
- **macOS:** the GPUI app needs Apple's Metal Toolchain. **Linux:** GPUI's system libraries
  (apt list in `.github/workflows/ci.yml`).
- **Test data** (`scratch/` is git-ignored, so recreate it):
  - `examples/setup-eshop.sh`: eShopOnWeb (MIT) in `scratch/eshop`, pinned commit, hook +
    MCP config. The reference codebase.
  - `examples/try-it.sh`: the small C# sample in `scratch/sample`.
- **Run:** `cargo run -p concede-app -- <repo>`; `CONCEDE_FRAME_TRACE=1` logs frame build
  times and the map read time.
- **Design iteration (Linux/KDE):** `examples/setup-shapes.py` makes `scratch/shapes/{tiny,
  tangled,enterprise}`; `examples/snapshot.sh <repo> <out.png> "<tokens>" [WxH]` screenshots
  the app in a state (`select=Web zoom`, `lens=1`, `portfolio`, `code`) inside a private
  invisible KWin session. Never screenshot the user's real desktop. The user watches the window and reports what they see; they
  care about the first impression, so show progress early.

## GPUI gotchas (pinned Zed rev c016f436) — don't rediscover these

- Scrollable elements need `.id(...)` before `overflow_*_scroll`.
- Scroll geometry is known only after a layout (`ScrollHandle` reads the previous frame);
  the view draws one extra "primed" frame. Use `on_scroll` + `cx.notify()`.
- Don't recreate a `ScrollHandle` under the same element id; reuse it and `set_offset`.
- Keyboard = `actions!` + `KeyBinding` under a key context, `on_action` on a
  `track_focus`'d root. Code mode switches the context to `ConcedeCode` (ADR 0009).
- No per-side border colour; `Pixels` wraps a private f32 (`f32::from(p)`).
- Background work: `cx.spawn(async move |this, cx| …)` awaiting
  `cx.background_executor().spawn(…)`; `this` is weak, `update` fails harmlessly.
- An element's laid-out bounds: a `canvas(prepaint, paint)` child; prepaint gets the final
  bounds (used for scroll-into-view in `map_view.rs`; use it for arrows too).
- Big maps: a frame builds every element; keep element counts bounded (semantic zoom, ADR
  0014). Anything over 16 ms on the UI thread is a bug.
- Never copy code from the Zed editor (GPL-3.0). Build on GPUI only.

## Working rules (short; full list in CLAUDE.md)

- Plan first, wait for the user's OK per step. Small commits; brief Rust notes for the user
  (senior .NET dev, newer to Rust) in commit messages or ADRs.
- Never push, merge or rebase unless the user says so. Ask before adding a dependency.
- Record design decisions as ADRs. `cargo clippy` and `cargo fmt` before each commit.
- **At the end of each step, update this file (`plans/prompts/CONTINUE.md`) and
  `docs/STATUS.md`, and commit them**, so the next session can always continue from here.
