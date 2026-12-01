# Concede: Vision

Whiteboard: https://claude.ai/artifact/FzVe3gGvpkRHq7TwwTPFrR (private to the owner; this file is the in-repo copy)

## Problem

AI now writes most code, but developers lose agency. Agents produce more code than anyone wants to review, diffs are walls of text, and the reasoning behind each change disappears when the session ends. AI tools sit beside the IDE and take it over instead of being part of it.

The deeper loss is understanding. With two or three agents running on different stories, or different codebases, people stop reading the code and stop holding the architecture in their heads. The art of problem solving fades: the human becomes a rubber stamp for output they no longer understand, and every context switch means rebuilding the picture from scratch. *(Amended 2026-11-29, ADR 0015.)*

The loss is temporal as well as architectural. The current loop is: write a prompt, hand off, watch a spinner for five or ten minutes, then face a pile of files whose shape you never saw take form. The person who asked for the work wasn't even present while it happened. That is the opposite of agency, and it is where the joy of making things goes to die. *(Amended 2026-11-30, ADR 0021.)*

## Goal

A free, open-source, native IDE for a new era of writing code. Not another VS Code clone. The human mostly steers, reviews and decides, and types sometimes, so the IDE is visual first and drops into code on a keypress. Snappy is non-negotiable: Rust, GPU-rendered UI.

Concede gives the thinking back to the human by letting them work *above* the code: at the level of architecture, constraints and intent. The AI does the legwork (writing, spotting problems, gathering evidence, laying out options); the human does the judgment, and dives into code only when it's worth it.

The point is to turn writing code back into a **continuous visual act with the human's agency in front**, instead of a prompt-and-wait black box. Four things together make that real, and nothing ships that doesn't serve them: **agency** (the human decides and steers), **visual** (the system is a place you navigate, not a wall of diff text), **real time** (you watch the work happen, you are not handed a finished pile), and **no context switch** (the model and the code live inside the one surface, never a terminal beside it). *(Amended 2026-11-30, ADR 0021.)*

## Principles

- Open source, local-first, bring your own model(s).
- Fast: every interaction should feel instant.
- Deterministic systems first, LLM judgment second.
- Every automated decision is logged and needs human sign-off. Critical ones block the commit.
- Decision history lives in the repo, next to the code.
- Don't chase feature parity with VS Code. Build a great navigator and reviewer plus a good-enough editor.
- Humans solve problems; AI does the legwork. Present problems with evidence and options, and let the human decide, rather than handing them code to read.
- Attention is the scarce resource. Few, high-precision signals beat many noisy ones. Never steal focus; route attention to what needs it.
- Facts and opinions look different. Deterministic facts (dependencies, rule violations, size) are always on; AI judgment is on demand, labelled as opinion, and cites facts as evidence.
- The human is present while the work happens. An agent's work shows on the map in real time as it lands, not revealed as a finished pile; presence replaces the prompt-and-wait black box. *(Added 2026-11-30, ADR 0021.)*
- AI is integrated at every level, not a sidecar and not a character. The model is reachable in context on any node or level and carries that context; it never opens a separate terminal, never interrupts, and wears no mascot. A tasteful, ambient presence that shows what it is doing — never a Clippy that nags with low competence. *(Added 2026-11-30, ADR 0021.)*

## Interaction model

- **Visual mode (home):** Code Map, story inbox, decision timelines. Fully keyboard-driven.
- **Zoom levels are levels of thinking.** Each level has its own questions and its own kind of decision; the human mostly works at levels 0–2, agents mostly at level 4, and one key moves between them:

  | Level | Shows | The human decides |
  |---|---|---|
  | 0. Portfolio | Every workspace and agent, sorted by who needs you | What deserves my attention next |
  | 1. Architecture | Components under a chosen lens (project, domain or layer), dependencies, declared constraints, health | Boundaries, patterns, constraints |
  | 2. Story | Where an intent landed and what it ripples into | Is this the right shape for the feature |
  | 3. Structure | Types and members | Does this type have one job |
  | 4. Code | Lines, with reasoning and findings beside them | Is this line right |

  Change heat, story lenses and findings show at every level, aggregated to that level.
- **Level 1 is a lens, not "the project view."** The architecture level draws the same nodes and edges grouped by **project**, by **domain** (bounded context) or by **layer**, switched in place. Domains don't map cleanly onto projects or namespaces, so they are **declared** in the Architecture Contract — the AI proposes them from the type-edge graph (clustering) and the human confirms or edits — which keeps them honest instead of a guess that drifts. A grouping is just another fact on a node, so new lenses are cheap. *(Added 2026-11-30, ADR 0021.)*
- **The change set is the spine across levels.** A set of changes (an agent's story, a commit, the uncommitted working tree) is a first-class object that projects onto every altitude: pick a change and its footprint lights up at every level — the domains it hits, the components, the types, the lines — and you drill down through them to the diff. Conversely, pick any node and see what changed inside it. The file-and-diff view is simply the deepest level (4), reached by drilling down, never a separate screen. *(Added 2026-11-30, ADR 0021.)*
- **AI in context, at every level, in real time.** The model is reachable on whatever node or level has focus and answers about *that* (a domain, a class, a change) without a terminal beside the IDE. While a model works, its edits show on the map as they land — nodes light up, the change ripples along edges to dependents and tests, the story's footprint grows — so the human watches the architecture change instead of a spinner. With several agents, each one's live footprint has its own colour (see Mission control). *(Added 2026-11-30, ADR 0021.)*
- **Workspaces and context switching:** several projects (or several agents on one project) are open at once as workspaces, switched instantly from a quick switcher or from Level 0. The unit of context is *(project, story)*: switching lands on that story's lens at the zoom level you left, with a "since you left" card (what changed, decisions made, what's waiting). Agents finishing or getting blocked never steal focus; they surface in the switcher and on Level 0.
- **Code mode:** one key on any node zooms into the code for that symbol (not just the file). Esc zooms back to the same spot on the map. The transition is a real zoom, so the user never loses their place.
- **Code in context:** while reviewing a story, code is shown inline in visual mode with criticality and history overlaid. Switch to code mode only to type.
- **Keybinds:** sensible default keybinds (like Zed) plus an optional vim mode. Example vim-style bindings in visual mode: `hjkl` move between nodes, `a` approve, `r` reject, `/` search, `?` show why.
- **Escape hatch:** "open in VS Code / Rider" on any file, so people can adopt Concede as a command center before switching editors.

## Pillars

1. **Project Wizard**: pick the project type (web app, mobile app, API, class library, game). Sets up a modular structure and writes a project spec (modules, critical zones) that the other pillars read. Can be re-run as a modularity check.
2. **Code Map**: structure first, files second. Changed areas glow, critical zones are marked. File view stays available on demand. The architecture level is a **lens** (project, domain or layer) over the same nodes; domains are declared in the contract and AI-proposed from the edge graph.
3. **Change Stories**: interactive change overview. AI output grouped by intent, ordered by dependency, boilerplate collapsed, critical code highlighted. Accept, edit or reject per group. A story can **originate from an external tracker** (Jira, Azure DevOps, a kanban/sprint board) imported through an extension: the card becomes a Concede story that drives agents and shows its footprint on the map, with notes, progress and raised bugs synced back two-way. Records stay local-first in the repo (each can carry an `external_ref` and sync state). Concede is not a task manager — an external task's only job is to feed the loop.
4. **History in Place**: hover or select any symbol to see its decision timeline: prompt, reasoning, rejected options, commits. Captured at write time, not reconstructed.
5. **AI Rules**: choose one or more models and give each a role (author, reviewer, test writer). Authority set per action and per zone. Rules stored in the repo.
6. **One Surface**: visual mode by default, code mode on a key. Hand edits and AI suggestions in the same place; AI treats your edits as context. The model is reachable **in context at every level** — ask about the focused domain, component, class or change and it answers about that, carrying the current level as context — so there is never a separate terminal to switch to.
7. **Architecture Contract**: the architecture is a declared, versioned file in the repo: components and layers, allowed dependencies, patterns ("validation lives in the domain model"), constraints. For an existing codebase the AI *proposes* one inferred from the code and the human confirms or edits it; from then on it is declared. Agents read it before writing (via MCP) and log changes against it; Concede checks it after, with deterministic facts, and shows drift on the map. The Project Wizard writes the first contract for a new project. The contract also holds **coding conventions**: deterministic ones come from existing tools (`.editorconfig`, formatters, Roslyn analyzers) and are facts; judgment ones are plain-language rules ("prefer guard clauses", "async all the way down") that agents read via MCP before writing and AI reviewers check against, labelled as opinion. As with the architecture, the AI proposes conventions inferred from the code and the human confirms them; one versioned, checked source replaces scattered agent instruction files.
8. **Findings**: problems worth a human's judgment, as first-class records next to decisions. A finding states the problem at the right zoom level, points at evidence (nodes that light up on the map), says why it matters, and lays out options with trade-offs. The human decides; the decision becomes a constraint in the contract, a task for an agent, or both, and the map shows the fix landing. Findings are few and high-precision by design.
9. **Extensions**: Concede is extensible at its core, not through a bolted-on plugin store. Everything it shows is *facts attached to nodes at a zoom level* plus *records* (decisions, findings); an extension contributes exactly those: facts and overlays on existing nodes ("runs as Azure Function X, 3% errors"), new nodes such as external systems at the architecture level (Azure SQL, Blob Storage, Stripe), findings, and actions governed by the AI rules. Concede's own features (structure, change heat, edges) are built as the first extensions, through the same provider contract. See "Extensions and outside actions" below.
10. **Live presence**: whenever a model works, its footprint shows on the map in real time — files light as they're touched, the change ripples along edges to dependents and tests, the story's footprint grows — so the human watches the work happen instead of waiting on a black box. The event source is the same agent hooks that capture edits today, treated as a live stream the app watches; nothing new is asked of the agents. With several models running, each gets its own colour and overlapping areas are flagged before they become merge conflicts (this is what Mission control renders at Level 0). Real-time feedback is the heart of the agency the product exists to restore. *(Added 2026-11-30, ADR 0021.)*

## Default AI rules (all editable)

| Action | Default | Who |
|---|---|---|
| Write code, low-risk zones | Allowed | Author model |
| Write code, critical zones | Suggest only | Author model, human approves |
| Write tests | Allowed | Test model |
| Review critical code | Required | A second, different model |
| Git commit | Ask | Any |
| Git push, merge, rebase | Never | Human only |
| Run terminal commands | Ask, or allowlist | Any |
| Install packages, network | Ask | Any |
| Read outside project folder | Never | Human can grant a path |
| Write outside project folder | Never | Human only |
| Outside actions via tools (cloud, storage, trackers), read | Ask, or allowlist per tool | Any |
| Outside actions via tools, write/deploy/delete | Never by default; grant per tool and zone | Human approves |

Every AI action is logged against the rule that allowed it, including actions outside the repo through MCP tools.

## Criticality engine

Criticality is computed from layered signals, not by an LLM re-scanning code:

1. **Declared**: the architecture contract, wizard spec, zone rules, user tags (e.g. a `[Critical]` attribute or comment marker).
2. **Code facts**: static analysis via tree-sitter and the language server (Roslyn LSP for C#): touches auth, money, data writes, public API.
3. **Blast radius**: number of dependents.
4. **History**: churn, bug-fix commits, reverts.
5. **AI tag**: set once by the model when it writes the code; only recomputed when that code changes.

Output: a score plus a human-readable reason, e.g. "Critical: writes the Orders table, 14 dependents".

## Version control layer

Build on top of git, don't replace it: GitHub, CI and review tools all speak git. AI works on several features at once, so the human-era model of one branch at a time plus tracked/untracked files doesn't fit.

Flow: agent sessions → decision log (knows which intent produced each change) → Change Stories (changes grouped by intent, all active branches and worktrees in one view) → review and approve (critical stories need sign-off) → clean commit, branch or PR.

- The decision log is the differentiator: existing tools (GitButler virtual branches) have to guess or ask which hunk belongs to which feature. We already know.
- Version control sits behind a `ChangeStore` trait in core so the engine can be swapped.
- Engine v1: plain git, worktrees and hunk-level staging. Engine later: Jujutsu (jj, Apache-2.0, Rust, no staging area, conflicts as data, operation-log undo).
- Shared working folder (one build) by default; isolated worktree when a story touches critical code so its tests run separately.
- Prior art to study, not depend on: git worktrees, GitButler (check its license), Jujutsu, stacked-diff tools, Whiteboard (/dev/fast), Bitloops.

## Architecture

Rust workspace. Language intelligence comes from standard protocols, not custom parsers.

```
/crates/concede-core   decision log, rules, criticality, ChangeStore (git)
/crates/concede-cli    CLI + MCP server for agents
/crates/concede-app    native GPUI app (visual mode, code mode)
/docs                vision and decision records
```

- UI: GPUI (Zed's GPU-accelerated UI framework, Apache-2.0). Do not fork the Zed editor itself (GPL-3.0); build on GPUI only.
- Language intelligence: LSP (Roslyn language server for C#), tree-sitter for syntax and structure.
- Debugging: DAP (netcoredbg for .NET).
- Core is a library used by both the CLI and the app; an optional JSON-RPC interface lets other clients connect later.

## Docs and whiteboard

Thinking happens in words and drawings as well as code, so both live in Concede and are tied to the map.

- **Docs as nodes.** Markdown (specs, ADRs, READMEs) renders natively with preview and is linked to the nodes it describes: a spec belongs to its component, an ADR to the code it shaped. "Which spec or decision explains this?" is one key away.
- **Whiteboard on the same canvas as the map.** Boxes, arrows and notes, stored as text in the repo (diffable, versioned, AI-editable). Real components can be dropped onto a board and stay live (heat, findings, status). A drawing can be **promoted to the architecture contract**: boxes become components, arrows become allowed dependencies, so drawing it out *is* declaring the architecture.
- **AI on the same board.** Agents read and propose changes through MCP; proposals appear as a suggestion layer the human accepts or rejects, like decisions. The human sketches the problem, the AI sketches options, the human picks.
- **Mermaid for interop.** Import/export (GitHub renders it, agents write it); the common subset (flowchart, sequence) renders natively, sharing the deterministic layered layout engine with the architecture level. No embedded JavaScript.

## Mission control (Level 0)

With several agents running, Level 0 is air-traffic control: one lane per agent or story across all workspaces, ordered by who needs the human: blocked on a question, story ready for review (size, risk), finding raised or constraint bent, then quietly working. Within one repo, each agent's working area shows live on the map **in real time, each in its own colour**, and overlapping areas are flagged before they become merge conflicts. The signal is the same agent hooks that capture edits today, watched as a live event stream (pillar 10) — Concede doesn't host the agents. Each workspace keeps its index warm in the background so switching stays instant.

## Extensions and outside actions

Agents increasingly act outside the repo through MCP servers (Azure, AWS, Google Drive, issue trackers), often with a bigger blast radius than any code change. Concede is the governance and overview layer for that, not just for code.

- **Protocol: MCP, out of process.** Concede is an MCP server for agents and also an MCP client for extensions. An extension is an MCP server following a small Concede convention (e.g. a tool returning facts keyed by node id or `file:lines`). Any language works, existing servers plug in, and a slow or crashing extension never touches the UI thread: results arrive async, are cached, and the UI draws whatever has arrived. WASM (sandboxed, in process) comes later for latency-sensitive extensions such as language grammars. No native dylib plugins (no stable ABI, needs `unsafe`, one crash kills the IDE).
- **Capabilities, granted explicitly.** Extensions declare what they need (read, write, network, which services); the human grants it per workspace. Secrets live in the OS keychain, never in the repo.
- **Outside actions are logged like edits.** Agent tool calls are captured through the same hooks as file edits, recorded against the rule that allowed them, and reviewable. Each workspace has a connected-tools overview (permissions, health, recent actions); Level 0 summarises across workspaces; external systems appear as components at the edge of the architecture level.

## Prototype path

1. Decision log: agent writes the why for each change into the repo.
2. Change stories: group a real AI diff by intent and review it.
3. Code map: tree-sitter + LSP graph of a real repo with change heat, as a lens (project/domain/layer) with the change set drilling through every level.
4. Native shell: Rust + GPUI with visual mode and one-key zoom into code.
5. Live presence: watch one agent edit on the map in real time off the hook stream; then several agents, each in its own colour (proves the core thesis; de-risks the biggest unknown).
6. Architecture contract (with conventions) and findings: AI proposes, human declares and decides, Concede checks. Docs as map nodes; whiteboard on the map's canvas.
7. Mission control: several workspaces and agents, attention routed to what needs it.
8. Extensions: MCP-client extensions, capability grants, external systems on the map, outside-actions timeline, external-tracker stories.
9. Full IDE: open source, snappy, default or vim keybinds.

## Open questions

- ~~Final name~~: Concede (decided 2026-11-24, ADR 0004).
- First language: C#/.NET via Roslyn LSP (assumed).
