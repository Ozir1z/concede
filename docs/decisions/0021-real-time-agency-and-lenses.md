# 0021. Real-time agency: live presence, Level 1 as a lens, the change set as a spine, AI without a mascot

- Status: accepted
- Date: 2026-11-30
- Amends: VISION.md (Problem, Goal, Principles, Interaction model, pillars 2/3/6, new pillar
  10, Mission control, Prototype path). Follows ADR 0015 (levels of thinking) and ADR 0017
  (facts on nodes, MCP extensions).

## Context

With Level 1 built and readable (ADRs 0019, 0020), a vision round sharpened *what the
product is for*. The current agentic loop — prompt, wait on a spinner, receive a pile of
files you never watched take shape — loses agency twice over: the human doesn't understand
the result (the decision log fights this) and wasn't present while it was made (nothing
fights this yet). The felt goal is to make coding a **continuous visual act with agency in
front**, and to bring back the joy of making things.

Four ideas came out of the discussion. This ADR records the decisions so the first-party
features don't hard-wire against them.

## Decision

1. **The thesis is four things at once: agency, visual, real time, no context switch.**
   Every feature must serve them; they are the knife that keeps scope honest (there are
   several possible products hiding in the ideas below — the map and live presence are the
   product, the rest earns its place by feeding the loop).

2. **Live presence is a pillar (pillar 10), and the heart of the thesis.** Whenever a model
   works, its footprint shows on the map in real time: files light as they're touched, the
   change ripples along edges to dependents and tests, the story's footprint grows. The
   event source already exists — the agent hooks that capture edits today (`concede
   capture` on Claude Code's PostToolUse) — treated as a **live event stream the app
   watches** (file-watch of `.concede/` and the worktree, deferred since Phase 2). Several
   models each get a colour; overlapping areas are flagged before they become merge
   conflicts. This is what Mission control renders at Level 0.

3. **Level 1 is a lens, not "the project view."** The architecture level groups the same
   nodes and edges by **project**, **domain** (bounded context) or **layer**, switched in
   place. Domains map cleanly onto neither projects nor namespaces, so they are **declared**
   in the Architecture Contract (AI-proposed from clustering the type-edge graph, human
   -confirmed), consistent with ADR 0015's "declared, not inferred live". A grouping is just
   another fact on a node (ADR 0017), so new lenses are cheap.

4. **The change set is the spine across levels.** A set of changes (a story, a commit, the
   working tree) is a first-class object that projects onto every altitude: pick a change →
   its footprint lights at every level and you drill to the diff; pick a node → see what
   changed in it. The file/diff view is the deepest level (4), reached by drilling down,
   never a separate screen. This is the full form of Phase 4 step 5.

5. **AI is integrated at every level, with no mascot.** The model is reachable in context on
   the focused node or level and answers about *that*, carrying the context, with no
   separate terminal. Explicitly **no character/mascot**: Clippy and Bonzi failed by
   interrupting with low competence, and a mascot also makes the product less slick. The
   presence is ambient and shows what it's doing (pillar 10); it never nags, never steals
   focus (an existing principle), never blocks.

6. **External-tracker stories, lean.** A story can originate from Jira/Azure DevOps/a kanban
   board, imported through an MCP extension (ADR 0017), becoming a Concede story that drives
   agents and shows its footprint on the map, with notes/progress/bugs synced back two-way.
   Records stay local-first; a record may carry an `external_ref` and sync state (cheap to
   anticipate in the schema). **Concede is not a task manager** — an external task's only
   job is to feed the loop.

## Alternatives rejected

- **A character/companion (Clippy, Bonzi, the paperclip).** Annoying, low-trust, and less
  slick; the value is a competent ambient presence, not a face. (User's call this round.)
- **Inferring domains live from namespaces or folders.** A guess that drifts and can't be
  checked; domains are declared and versioned like the rest of the contract (ADR 0015).
- **Making Level 1 hard-wired to projects.** It would dead-end the domain and layer views
  that the same node/edge/fact substrate gives nearly for free.
- **Building a task-manager / PM surface inside Concede.** Scope death; external tasks feed
  the agency loop, they don't turn Concede into Jira.
- **Treating real-time feedback as a far-future nicety.** It is the core differentiator and
  the "oh wow"; the hook stream already provides the events, so it is pulled forward in the
  prototype path (now step 5, before the contract).

## Consequences

- The capture path must be designed as a **live event bus**, not a one-off write: the app
  needs to watch `.concede/` and the worktree and render incrementally (ties off the
  Phase 2 file-watching deferral).
- Decision/story records should anticipate an `external_ref` + sync state before the schema
  next changes (no change needed yet).
- Stable node ids (ADR 0016) now also key live-footprint highlights and lens groupings;
  keep them stable.
