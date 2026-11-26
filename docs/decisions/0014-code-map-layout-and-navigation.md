# 0014. Code Map view: nested regions, tree navigation, semantic zoom

- Status: accepted
- Date: 2026-11-26

## Context

Phase 4 step 2 makes the Code Map (ADR 0012, model in ADR 0013) the app's home. It's the
first impression of "a different kind of IDE", so it has to be legible, stable and inside
the 16 ms frame budget. The story inbox must stay reachable, since that's where review
happens.

## Decision

1. **Layout: nested regions, laid out by flexbox.** Each namespace is a titled region; its
   types are fixed-width cards in a wrapping grid; each card lists its members as rows
   (kind glyph, name, a small size bar ∝ √lines); nested types are cards inside their
   parent. Containment *is* the structure, positions are deterministic (same map → same
   picture, so spatial memory works), and GPUI's flex layout does the geometry, so there's
   no layout code of ours to make slow.

2. **Keyboard navigation follows the tree.** `CodeMap::step` (core, pure, tested) moves
   the selection — a path of child indices — to the next/previous sibling, into the first
   child, or out to the parent. Bound to the existing actions so both keymaps work:
   `j/k`/`↑↓` sibling, `l`/`→`/Enter into, `h`/`←`/Esc out. The selected node scrolls
   itself into view after layout (a `canvas` marker reads its bounds in prepaint),
   only when the selection moved, so it never fights manual scrolling.

3. **Map is home; `v` toggles to Stories.** The header shows `Map | Stories` tabs (also
   clickable). Each view keeps its own selection. Review and code mode act only in the
   Stories view for now; zoom-into-code from the map is step 4.

4. **Read in the background.** The window opens immediately with "Reading the code
   structure…"; `CodeMap` is built on GPUI's background executor and swapped in.

5. **Semantic zoom for big maps.** Above ~600 nodes, namespaces that don't contain the
   selection draw their types as compact chips (badge, name, member count); the namespace
   you're in expands to full cards. Cards with more than 12 members collapse to 8 plus
   "+N more" unless the selection is inside. Measured in a debug build: sample repo
   ~0.2 ms per frame; a synthetic 600-file / 1800-type repo went from 36 ms to ~8 ms.

## Known limits

- Element count still grows with the number of types (chips). Thousands of files will
  need off-screen culling (e.g. placeholder regions sized from the previous frame's
  measured heights). Not needed for v1 targets; revisit with a real large repo.
- `j/k` moves between siblings in tree order, which across a wrapping card grid means
  left-to-right, then down. Spatial (on-screen) movement can be added if this feels off.

## Alternatives rejected

- **Force-directed graph.** Non-deterministic and jittery, and we have no edges yet
  (dependencies need LSP, deferred), so it would be floating dots.
- **Squarified treemap sized by lines of code.** Shows size well, but small members
  become unreadable slivers and labels clip; a custom geometry pass also costs frame time.
  Size is shown instead as a per-member bar.
- **Spatial navigation first.** Needs element positions from the previous layout and
  tie-breaking rules; tree movement is predictable and testable in core.

## Rust/GPUI notes

- The selected node's "scroll into view" uses `canvas(prepaint, paint)`: its prepaint
  closure gets the element's final bounds after layout. The flag it checks is an
  `Rc<Cell<bool>>` — shared, single-threaded interior mutability (like a reference-typed
  bool box), because the closure must be `'static` and can't borrow the view.
- `cx.spawn(async move |this, cx| …)` runs on the UI thread and `await`s
  `cx.background_executor().spawn(…)` for the blocking read; `this` is a weak handle, so
  `this.update(..)` simply fails if the window has closed.
