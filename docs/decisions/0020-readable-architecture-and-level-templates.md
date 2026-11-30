# 0020. A readable architecture level, and templates for every zoom level

- Status: accepted
- Date: 2026-11-30
- Refines: ADR 0019 (Level 1 as built), ADR 0015 (zoom levels). Between Phase 4 steps 4
  and 5.

## Context

The user's first look at Level 1 (ADR 0019) was "I don't hate it, but a bit chaotic."
On eShopOnWeb the view drew all 23 dependencies. Three test projects sat on top and ran
lines into almost every box, and long arrows made a row of arrowheads at the bottom. A
synthetic 20-project solution was worse: spaghetti, and wider than the window.

We wanted many fast design iterations before real testing, judged on more shapes than
eShopOnWeb, and a first version of every zoom level so the whole zoom path can be felt.

## Decision

**Iterate on screenshots of the real app, not a mock-up.**
- `CONCEDE_SNAPSHOT` opens the app straight into a state, such as `select=Web zoom`,
  `lens=1`, `portfolio` or `code`. `CONCEDE_WINDOW` sets the window size.
- `examples/snapshot.sh` captures it inside a **private, invisible KWin session**
  (`kwin_wayland --virtual` plus its own D-Bus). That way a capture can only contain
  the app and never takes focus from the desktop. (Linux/KDE only. It's a developer aid.)
- `examples/setup-shapes.py` generates three solution shapes under `scratch/shapes`:
  `tiny`; `tangled` (an undeclared cycle, a missing reference and an unused reference);
  and `enterprise` (20 projects, test projects, a shared test helper).

**Level 1 draws the structure, and details on demand:**
1. **The skeleton only.** The overview draws the transitive reduction of the declared
   references (`ComponentEdge::implied`, `layout::redundant_edges`) plus every undeclared
   use, which is the signal. Implied and transitive edges appear for the selected box.
   eShopOnWeb drops from 23 arrows to 6.
2. **Tests out of the way.** Test projects (`Component::is_test`) become one *Tests* box.
   A project is a test project if it references `Microsoft.NET.Test.Sdk`, sets
   `IsTestProject`, or lives under a `test`/`tests` folder. The box sits in a row of its
   own above the architecture. Its arrows show only when it is selected, and they never
   affect the layers.
3. **Layers come from structure.** `layout_with` takes the layering edges separately, so
   undeclared or implied uses can't pull boxes around. In `tangled` the cycle now shows
   as one red upward arrow, where before it flipped half the graph.
   `LayoutOptions::sink_sources` moves an entry point (a client SDK) down next to what it
   uses instead of leaving it in the top row with a long arrow.
4. **One entry and one exit per box.** Arrows meet at the middle of each box side, so the
   eight arrows into *Application* become one merging fan. The two arrows of a two-way
   dependency split slightly. Same-layer arrows dip below the layer as a U.
5. **Labels for .NET names.** The dotted prefix is small on top (`Infrastructure.`), the
   last segment is the name, and the size sits on the right. The legend shows only with
   nothing selected. The summary says how many dependencies are hidden.

**Templates for Levels 0, 2 and 4** (`levels.rs`). They use real data and layout but only
placeholder depth:
- **Level 0, Portfolio:** the repository as a card with a thumbnail of its architecture.
  Esc at the top of Level 1 goes there.
- **Level 2, Story lens** (`s` on Level 1): choose a story, and the projects it touched
  glow with a file count. Everything that depends on them (following any edge, tests
  included) is marked *may be affected*. Enter zooms into the project the story touched
  most, and Esc comes back to the lens. When no stories are recorded,
  `CONCEDE_FIXTURES=1` adds labelled example stories.
- **Level 4, Code:** Enter on a type or member in Level 3 shows its file read-only with the node's
  lines highlighted. Esc returns to the same spot.

**Where am I, and the mouse everywhere** (follow-up the same day):
- A **level bar** under the header shows all five levels (`0 Portfolio › 1 Architecture ›
  2 Story › 3 Structure › 4 Code`), with the current one lit and the place inside it on the
  right. Click a level to jump there, keeping your place: the selected project, the
  Level 3 selection. Levels that need a selection first (Structure needs a project, Code
  needs a type or member) are shown faded.
- **Double-click does what Enter does**, everywhere: a project zooms in, a story zooms into
  its main project, the portfolio card opens the repo, and a namespace opens up. A
  **class or member opens its code** directly. Clicking empty canvas clears the Level 1
  selection, and the mouse's **back button** steps up a level like Esc.
- **Enter matches double-click** on Level 3 (the user's call): a type or member opens its
  code. Enter gets its own `Open` action (keymap name `open`), so `l`/→ (`FocusDetail`)
  keep stepping into a type's members and open code only at a leaf.

## Alternatives rejected

- **An HTML prototype for the design rounds.** Faster to tweak, but it would judge a
  different renderer and layout. The snapshot loop made the real app nearly as fast.
- **Screenshotting the active desktop window.** The first attempt captured whatever
  window was in front, which was another app. Never again: captures run in the private
  nested session.
- **Edge bundling** (merging parallel long edges into trunks). The skeleton plus merged
  ports removed most of the need, for far less code. We can revisit it on larger
  solutions.
- **Scaling the graph to fit the window.** GPUI text doesn't scale cleanly, and the
  skeleton made eShopOnWeb and the 20-project shape fit at 1100–1400 px. Revisit with
  semantic zoom for 50+ projects.
- **Drawing tests like any other project.** They use everything, so on eShopOnWeb they
  produced most of the lines and said nothing about the architecture.

## Consequences

- The overview hides information on purpose. The summary line says so, and selecting a
  box (or the lens) brings it back.
- Grouping and roll-up live in the app's view model (`arch_view.rs`, unit-tested). If
  boards or extensions need groups too, they move to core.
- The lens is the first half of Phase 4 step 5. Change heat and the Level 3 lens still go
  through the fact seam (ADR 0017).
