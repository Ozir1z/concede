# 0017. Extensions and outside actions: MCP-first, facts on nodes, governed by rules

- Status: accepted (design constraint now; built in a later phase)
- Date: 2026-11-29
- Amends: VISION.md (pillar 9 Extensions, AI rules table, "Extensions and outside actions",
  prototype path).

## Context

People wire their agents into third-party tools through MCP servers: Azure, AWS, Google
Drive, issue trackers. Two needs follow:

1. **Agents act outside the repo**, often with a bigger blast radius than any code change
   (deploying, deleting storage, editing shared documents), and today nothing shows or
   governs that next to the code.
2. **People will want to extend Concede**: new languages, overlays from their own systems,
   findings producers, external systems on the architecture map.

Neither is built now, but if it isn't part of the design, the first-party features (map,
heat, edges) will hard-wire assumptions that make extensions second-class later.

## Decision

1. **One extension model: facts on nodes, plus records.** Everything Concede shows reduces to
   facts attached to nodes at a zoom level, and records (decisions, findings, reviews). An
   extension contributes those: facts/overlays on existing nodes, new nodes (external
   systems at Level 1), findings, and actions.

2. **First-party features are the first extensions.** Structure (tree-sitter), change heat
   (decision log, git) and edges go through an internal fact-provider contract in core as
   we build Phase 4 steps 4–5. Third-party extensions later implement the same contract.

3. **MCP-first, out of process.** Concede becomes an MCP *client* as well as a server; an
   extension is an MCP server following a small Concede convention (facts keyed by node id
   or `file:lines`). Results are async and cached; the UI never waits on an extension.
   WASM in process later, only for latency-sensitive extensions (e.g. grammars).

4. **Outside actions are governed and logged like edits.** The AI rules extend to tool
   actions (read: ask or allowlist; write/deploy/delete: human approves by default, granted
   per tool and zone). Agent tool calls are captured through the same hook path as edits
   (Claude Code's PostToolUse can match `mcp__.*`) and logged against the rule that allowed
   them. Each workspace gets a connected-tools overview; Level 0 summarises across them.

5. **Capabilities are declared and granted.** Extensions declare what they need; the human
   grants it per workspace. Secrets go in the OS keychain, never in the repo.

## Constraints that apply now

- **Stable node ids** (ADR 0016) are the key extensions attach facts to; keep them stable.
- **New overlays go through a provider interface in core**, not straight into the app.
- **Decision records must be able to describe non-code actions** (tool, arguments summary,
  authority) when the schema next changes; no change needed yet.

## Alternatives rejected

- **Native Rust plugins (dylibs).** No stable ABI, requires `unsafe` (forbidden by our
  lints), and one crashing plugin takes the IDE down.
- **A separate plugin system with its own protocol.** MCP already exists, agents already
  speak it, and existing servers would plug in for free.
- **Ignoring outside actions (code-only scope).** The vision is "every automated decision is
  logged and needs human sign-off"; an agent deploying to the cloud is the most important
  decision of all to cover.
