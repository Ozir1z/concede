# 0015. Thinking above the code: zoom levels, architecture contract, findings, workspaces

- Status: accepted
- Date: 2026-11-29
- Amends: VISION.md (Problem, Goal, Principles, Interaction model, pillars 7–8, Mission
  control, Prototype path). Re-plans the rest of Phase 4 (ADR 0012) and the phases after.

## Context

Phase 4 steps 1–2 (ADRs 0013, 0014) produced a structure map: namespaces as regions, types as
cards, members as rows. Seeing it running, the user's verdict: "pretty cool", but it's a class
browser in boxes, not yet a map and not an "oh wow". Structure alone can't be the wow; every
IDE can show structure.

The discussion that followed sharpened the problem Concede exists to solve. Agentic coding
produces so much code that people stop looking at it; with two or three agents running on
different stories or codebases, the human loses the architecture, the art of problem solving,
and their place on every context switch. Showing *what changed* faster (a nicer diff viewer)
doesn't fix that. Letting the human work at a higher level than the code does.

The first real codebase confirms the structural point: eShopOnWeb (MIT, cloned into
`scratch/eshop`) has 254 C# files in 10 projects but **78 namespaces**; a namespace grid
can't be the home, while the 10 projects (with their dependency arrows) are a natural
architecture level.

## Decision

1. **Zoom levels are levels of thinking** (VISION interaction model): 0 Portfolio, 1
   Architecture, 2 Story, 3 Structure, 4 Code. Each has its own questions and decisions; heat,
   story lenses and findings aggregate to every level. The Step 2 cards are **Level 3**, not
   the home. The single-project home becomes **Level 1, Architecture**.

2. **Architecture Contract (pillar 7): declared, with AI proposals.** A versioned file in the
   repo declares components/layers, allowed dependencies, patterns and constraints. For an
   existing codebase the AI proposes one inferred from the code (projects, namespaces,
   references); the human confirms or edits it, and from then on it's a contract, checked by
   deterministic facts. Agents read it via MCP before writing and log against it (the
   existing `allowed_by` field is the hook). *Rejected:* live inference with no file. An
   inferred architecture is a guess that shifts as the code drifts; only a declared one can be
   checked, versioned and reviewed.

3. **Findings (pillar 8)** are first-class records next to decisions: problem (at a zoom
   level), evidence (map nodes), why it matters, options with trade-offs, and the human's
   decision, which becomes a constraint and/or an agent task. First producer: an external
   agent over MCP (`record_finding`), consistent with Concede not hosting models yet.
   Precision over recall: facts and opinions are visibly different.

4. **Workspaces and mission control (Level 0).** Several projects/agents open at once,
   switched instantly; the unit of context is (project, story), restored with a "since you
   left" card; attention routed by who needs the human; never steal focus. Agent status from
   hooks, not from hosting agents. **Not built now, but designed for now:** the app's
   single-repo `ConcedeRoot` state will be split into a per-repo `Workspace` during Phase 4
   app work, while that is still cheap.

5. **eShopOnWeb is the reference codebase** (`scratch/eshop`, git-ignored, not vendored). We
   run real Claude Code sessions on it with capture hooks so the decision log holds genuine
   stories, and use it for performance checks. `scratch/sample` stays for tiny tests.

## Re-plan

**Phase 4 — Code Map, revised** (done: step 1 structure index, step 2 structure level):

3. **Reference codebase + edges.** eShopOnWeb with a few real agent stories logged; a
   tree-sitter reference index (type-level "uses", from type names in signatures and bodies,
   resolved against the map with `using` directives). Everything after depends on edges.
   Also: bind `j`/`k` in the default keymap (today only arrows work there).
4. **Architecture level (Level 1) as home.** Components from `.csproj` files (and their
   project references), dependency arrows between them, inferred layering; zoom into a
   component reaches Level 3. Includes the `Workspace` refactor.
5. **Change heat and story lens at every level.** Decision-log hunks mapped onto node spans,
   story colours, unreviewed vs reviewed, uncommitted unexplained changes; select a story to
   dim everything outside its footprint; ripple along edges to dependents and tests.
6. **Zoom to code (Level 4)** with reasoning beside it; Esc returns to the same spot.

**Phase 5 — Architecture Contract:** contract file format and schema; AI proposal via MCP
(`propose_architecture`) and a confirm/edit flow; deterministic checks (dependency rules,
layer violations, cycles) shown as seams on Level 1; agents read it via MCP.

**Phase 6 — Findings:** `record_finding` over MCP, finding records in `.concede/`, findings
on the map at their level, a decide flow (option → constraint and/or agent task).

**Phase 7 — Workspaces and mission control:** multiple workspaces, quick switcher, Level 0
lanes, agent status from hooks (to verify which Claude Code hooks report waiting/finished),
"since you left" cards.

**Later, unchanged:** criticality engine (now fed by the contract), LSP (Roslyn) precision for
references and blast radius, version-control-by-story, hosting agents (One Surface), the
Project Wizard (writes the first contract for new projects).

## Alternatives rejected

- **Keep the namespace/type map as home and add heat (the original step 3).** Faster to a
  demo, but on a real repo (78 namespaces) it's an inventory, and it keeps the human at the
  class level, which is the problem we're solving.
- **Project tabs as the answer to context switching.** Tabs move you between projects but
  don't tell you which one needs you or restore your mental state; that's what Level 0 and
  "since you left" are for. A switcher remains the mechanism.
- **AI findings first, before edges and the contract.** Without deterministic facts to cite,
  findings are opinions with no evidence, and trust erodes quickly.
