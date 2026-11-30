# 0019. Architecture level: components from .csproj, a reusable layered-layout engine

- Status: accepted
- Date: 2026-11-29
- Implements: ADR 0015 (Level 1 is home), ADR 0018 (reusable canvas + layout engine),
  ADR 0017 (fact-provider seam). Phase 4 step 4.

## Context

ADR 0015 made the levels of thinking the interaction model and decided the single-project
home is **Level 1, Architecture** — components with dependency arrows — not the Level 3
structure cards built in steps 1–2. eShopOnWeb has 254 C# files in **78 namespaces** but
only **10 projects**, so the projects (and their references) are the natural home.

We already have the pieces this builds on: the `CodeMap` structure index (ADR 0013) and
type-level `Edge`s with stable ids (ADR 0016). What's missing is a component model, a way
to lay a graph out deterministically (ADR 0018 wants this reusable for boards and Mermaid),
and the fact-provider seam (ADR 0017) that overlays are meant to flow through.

## Decision

1. **Components come from `.csproj` files.** Each project file is one `Component`
   (`crates/concede-core/src/components.rs`). Its **id is the project file's repo path**
   (unique and stable — the key extensions attach facts to, ADR 0017); its display **name**
   is the file stem. Every type is assigned to the component whose directory is the
   **longest path-prefix** of the type's file, so nested projects win over their parents;
   types under no project are counted as `ungrouped`.

2. **Declared references and actual usage are both shown.** `<ProjectReference Include="…">`
   paths are parsed (quick-xml) and resolved against the project's directory to another
   component id. Component edges are the **roll-up of `CodeMap` type edges** between
   components. Each ordered pair carries a status:
   - **Declared** — referenced *and* used,
   - **Transitive** — used, not declared directly, but reachable through declared
     references. MSBuild flows `ProjectReference`s transitively, so the compiler allows it;
     drawn as allowed, not as a violation (on eShopOnWeb every "undeclared" use was this),
   - **Undeclared** — used across components with no declared path (used-but-undeclared),
   - **DeclaredUnused** — a `ProjectReference` with no actual type usage.

   Declared-but-unused and used-but-undeclared are both architecture signals, surfaced as
   distinct arrow styles on Level 1 and, later, checked against the contract (Phase 5).

3. **A reusable, deterministic layered-layout engine** (`crates/concede-core/src/layout.rs`),
   pure and unit-tested, no GPUI types — just `f32` geometry. Generic over node ids, caller
   -supplied node sizes and directed edges. Sugiyama subset: break cycles deterministically,
   layer by longest path, order within layers with median sweeps (id tie-break) to reduce
   crossings, then assign coordinates. Orientation configurable (default top→bottom, arrows
   pointing down to dependencies). Components use it now; the whiteboard and Mermaid reuse it
   (ADR 0018).

4. **A minimal fact-provider seam** (ADR 0017). A `FactProvider` trait keyed by stable node
   id, with structure/edge overlays exposed through one in-process provider. This is the
   seam step 5's change-heat and story lens plug into as a second provider — introduced at
   the size step 4 needs, not the whole system.

5. **`Workspace` refactor in the app** (ADR 0015). The per-repo state in `ConcedeRoot`
   (root, data, map, selection, scroll, zoom level, component model) moves into a
   `Workspace`; `ConcedeRoot` holds one for now. No switcher (that is Phase 7), but the
   split happens now while it is cheap.

## As built (UI half, 2026-11-30)

- **Transitive** is a fourth status (see 2): on eShopOnWeb all seven "undeclared" uses were
  reachable through declared references, so flagging them would have made Level 1 cry wolf.
- **Lanes for long edges.** Edges spanning several layers get a virtual node per layer
  crossed, ordered with the boxes, so arrows pass between boxes instead of through them;
  `Layout::edges` returns the waypoints and `route_edges` spreads the ports per box side.
- **The overview starts unselected.** Arrows show at full strength; `j`/`k` select a
  project (outgoing arrows accent, incoming teal, the rest fade), and only then are its
  transitive uses drawn. Used-but-undeclared stays red regardless (it's the signal).
- **Zoom.** Enter (or double-click) opens the project's Level 3, precomputed per project
  in the background (`ComponentMap::structure_of` → `CodeMap::retain_types`); `Esc` steps
  out through the tree and, at its top, back to Level 1 on the same project. Sources are
  parsed once for both levels (`Concede::component_map_of`).

## Alternatives rejected

- **Infer components from namespaces or folders, with no project files.** Namespaces are
  too fine (78) and fluid; `.csproj` is the declared unit of a .NET solution, with real
  dependencies to check against. Languages without a project file get a folder-based
  provider later, through the same seam.
- **A general graph-layout crate.** None is both GPUI-friendly and reusable for the
  whiteboard/Mermaid subset we need; the engine is small, must be deterministic for diffable
  boards, and is wanted in core anyway (ADR 0018).
- **Draw arrows from laid-out element bounds (the prepaint dance).** The layout engine
  already knows every box's coordinates, so arrows are computed from those directly and
  painted in one canvas overlay — deterministic, no round-trip through a primed frame.
- **Regex/substring scan of `.csproj`.** Fragile against commented-out refs, `Condition`s
  and formatting; quick-xml is well-known and robust (dependency approved by the user).
