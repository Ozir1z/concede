# 0018. Conventions in the contract, docs as map nodes, a whiteboard on the map's canvas

- Status: accepted (design constraint now; built in later phases)
- Date: 2026-11-29
- Amends: VISION.md (pillar 7 conventions, "Docs and whiteboard", prototype path).

## Context

The user wants to dictate coding styles, read and write markdown with preview (including
diagrams), and "draw stuff out" on a proper whiteboard, all integrated so AI can work with
it. These fit ADR 0015's direction (humans think above the code) only if they're part of
the existing model rather than separate features.

## Decision

1. **Coding conventions are a section of the Architecture Contract (pillar 7).**
   Deterministic conventions come from existing tools (`.editorconfig`, formatters, Roslyn
   analyzers) and are facts; judgment conventions are plain-language rules agents read via
   MCP and AI reviewers check, labelled as opinion. AI proposes, human confirms, as with
   the architecture. Built with the contract (Phase 5).

2. **Docs are map nodes.** Markdown renders natively in GPUI (parser: a well-known crate
   such as `pulldown-cmark`, to be agreed when added) and links to the nodes it describes.
   Small; can come early (after Phase 4).

3. **The whiteboard shares the map's canvas engine.** Boards are text in the repo
   (diffable, AI-editable), can hold live map nodes, can be promoted to the contract
   (boxes → components, arrows → allowed dependencies), and accept AI proposals as a
   suggestion layer over MCP. After Phase 5.

4. **Mermaid for interop, not as the engine.** Import/export, native rendering of the
   common subset (flowchart, sequence) using the same deterministic layered layout as the
   architecture level. No embedded JavaScript.

## Constraint that applies now

Phase 4 step 4 builds the canvas and the layered graph layout as a **reusable engine**
(nodes, edges, regions, deterministic layout), not as code specific to the architecture
view, so boards and Mermaid rendering can reuse it.

## Alternatives rejected

- **Embedding a web view / Mermaid.js.** Not native, not snappy, a second UI stack.
- **Styles only in agent instruction files (CLAUDE.md etc.).** Unversioned per tool,
  unchecked, and invisible to the human on the map.
- **A separate whiteboard tool, linked by URL.** Drawings can't reference live code nodes or
  become the contract, and agents can't act on them through the same surface.
