# Continue Concede (always the latest handoff)

This file is the **current** handoff prompt. It is updated at the end of every step and
committed, so after `git pull` on any machine you can paste everything below the line into
Claude Code at the repo root and carry on. Older prompts in this folder are history.

*Last updated: 2026-11-29, after Phase 4 step 4 core half (ADR 0019): components,
layout engine, fact-provider seam. UI half (4d Workspace refactor, 4e architecture view)
still to do.*

---

We're building **Concede**, a free, open-source, native IDE for AI-augmented coding, in Rust
with GPUI. Read these first, in this order; they are the source of truth:

1. `CLAUDE.md`: commands, layout and working rules (follow them).
2. `docs/VISION.md`: goals, principles, interaction model (zoom levels), the nine pillars,
   docs and whiteboard, mission control, extensions.
3. `docs/STATUS.md`: what's done per phase and the re-planned roadmap.
4. `docs/decisions/`: ADRs 0001–0018. Most relevant now: **0013** (structure index),
   **0014** (map view), **0015** (thinking above the code: zoom levels, contract, findings,
   workspaces, the re-plan), **0016** (type-level edges), **0017** (extensions: facts on
   nodes, MCP-first) and **0018** (conventions, docs as nodes, whiteboard on the map's
   canvas).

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
- Tests green (`cargo test --workspace`), clippy and fmt clean.

## Open items from the user

- **Real agent stories on eShopOnWeb** (user runs these): set up with
  `examples/setup-eshop.sh`, then run 2–3 Claude Code sessions in `scratch/eshop` (e.g.
  order cancellation; stock per catalog item; a discount code) and check
  `concede stories` / `concede inbox`. Ask the user how it went; fix capture problems first.

## Next: Phase 4 step 4 UI half — the architecture view (ADR 0019)

The **core half is done** (all on `main`, tests/clippy/fmt green): `components` (4a),
`layout` engine (4b) and the `facts` seam (4c). Inspect with `concede components [--json]`.
ADR 0019 records the decisions. Two steps remain, both in `concede-app`:

- **4d — `Workspace` refactor** (ADR 0015): move the per-repo state out of `ConcedeRoot`
  into a `Workspace` struct (root, `AppData`, map state + selection + scroll + reveal,
  `view`, the new zoom level, and the component model/layout). `ConcedeRoot` holds one for
  now; no switcher (Phase 7). Mechanical, no behaviour change — verify with build + tests +
  clippy. Keep it its own commit so the diff is reviewable.
- **4e — architecture view** (`crates/concede-app/src/arch_view.rs`): the new home (Level
  1). Components as boxes positioned from `concede_core::layout` coords; all dependency
  arrows painted in one full-size `canvas` overlay computed from the same coords (no
  element-bounds round-trip), with distinct styles for Declared / Undeclared (used-but
  -undeclared) / DeclaredUnused (declared-but-unused). `j/k`/arrows move between components;
  Enter → Level 3 filtered to that component (reuse `map_view`, restrict roots to the
  component's types); Esc → back to Level 1 at the same component. `v` → Stories stays.
  **Needs running the app to verify first impression — do this when you can launch it.**

Building blocks already in core: `ComponentMap` (`component_map()` on `Concede`),
`layout::layout(nodes, edges, opts)`, and `Facts`/`StructureFacts`. Add a `ZoomLevel` enum
in the app.

After step 4: step 5 change heat + story lens at every level (ripple along edges), step 6
zoom to code. Then Phase 5 Architecture Contract (with conventions), Phase 6 Findings,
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
  times and the map read time. The user watches the window and reports what they see; they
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
