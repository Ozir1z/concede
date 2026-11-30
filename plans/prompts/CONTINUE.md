# Continue Concede (always the latest handoff)

This file is the **current** handoff prompt. It is updated at the end of every step and
committed, so after `git pull` on any machine you can paste everything below the line into
Claude Code at the repo root and carry on. Older prompts in this folder are history.

*Last updated: 2026-11-30, after the level bar, mouse parity and Enter-opens-code (ADR
0020). Pushed to `origin/main` so the user can continue on another device. Next: the
user's hands-on check of the zoom path and agent sessions, then step 5.*

---

We're building **Concede**, a free, open-source, native IDE for AI-augmented coding, in Rust
with GPUI. Read these first, in this order; they are the source of truth:

1. `CLAUDE.md`: commands, layout and working rules (follow them).
2. `docs/VISION.md`: goals, principles, interaction model (zoom levels), the nine pillars,
   docs and whiteboard, mission control, extensions.
3. `docs/STATUS.md`: what's done per phase and the re-planned roadmap.
4. `docs/decisions/`: ADRs 0001–0020. Most relevant now: **0015** (thinking above the
   code: zoom levels, contract, findings, workspaces, the re-plan), **0016** (type-level
   edges), **0017** (extensions: facts on nodes, MCP-first), **0018** (conventions, docs as
   nodes, whiteboard on the map's canvas), **0019** (architecture level, layout engine,
   as built) and **0020** (readable Level 1, templates for levels 0/2/4, the snapshot loop).

## The point

AI writes most of the code now; with two or three agents running, people stop reading it
and lose the architecture and the art of problem solving. Concede gives the thinking back
by letting the human work **above the code**: zoom levels are levels of thinking (0
Portfolio, 1 Architecture, 2 Story, 3 Structure, 4 Code). The human decides at levels 0–2,
agents work at level 4. The decision log (which intent produced which change, recorded at
write time) is the differentiator.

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
- Tests green (`cargo test --workspace`), clippy and fmt clean.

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

## Next: Phase 4 step 5 — change heat + story lens at every level

**Show a plan and wait for the user's OK before writing code.** Starting points:

- A second fact provider (ADR 0017 seam, `concede_core::facts`): change heat per node id
  from the decision log + git (which types/components changed, how recently, by which
  story). Roll type-level heat up to components with `ComponentMap::owner_of`.
- Level 1: boxes glow by heat. The Level 2 story lens exists as a template
  (`ArchModel::lens`, `levels.rs`): move its data onto the fact seam, and carry it into
  Level 3 (changed types/members marked, with the story's line ranges).
- Keep the UI cheap: compute in the background with the map; the canvas already paints
  arrows from precomputed routes.

Possible polish (only if the user asks): fit-to-window or semantic zoom for 50+ projects,
expanding the Tests box, Level 3 restyle to match Level 1, keyboard spatial navigation
(arrows between layers), real workspaces on Level 0 (Phase 7).

After step 5: step 6 zoom to code (Level 4). Then Phase 5 Architecture Contract (with conventions), Phase 6 Findings,
Phase 7 Workspaces and mission control, then Extensions, docs and whiteboard (ADRs
0015–0018).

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
