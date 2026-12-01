# 0023. LLM-structured repos: the model proposes once, the IDE reads a file

- Status: accepted (direction; design details settle when it's built)
- Date: 2026-12-01
- Builds on: ADR 0017 (facts on nodes, MCP-first), ADR 0018 (conventions, docs),
  ADR 0019/0020 (architecture level, level templates), ADR 0021 (AI without a mascot),
  ADR 0022 (step D: agent from a node).

## Context

On a big real solution (39 projects) Level 1 "looks crazy": deterministic rules (project
references, folder names, test/infrastructure heuristics) produce boxes, not a picture a
developer recognises. Knowing that six projects are "the orders domain", four are
plumbing and three are legacy is judgement. A generic wizard ("which projects are your
domain?") is tedious and still needs that judgement from the user. The user's view: we
can't do a good generic structuring step without an LLM, and the same pass could also
write the notes, conventions and agent skills the IDE needs to work well.

## Decision

1. **The LLM structures a repo once and writes a checked-in file.** A structuring run
   (Claude Code headless, through the same plumbing as step D) reads project names,
   references, folders, READMEs and existing docs, and writes `.concede/architecture.toml`
   (name not final): groups, layers, display names, a one-line purpose per group, projects
   to hide or demote. Normal loading only *reads* that file. No model on the load path:
   opening stays instant, offline and token-free.
2. **The deterministic map stays the baseline.** Without the file the app shows today's
   rule-based map. The file refines it; it never becomes a requirement.
3. **Proposals are reviewed, not applied.** The structure appears on the map as a proposal
   to accept or adjust, like an agent's decision in the log (ADR 0021). Every grouping must
   reference real paths/projects; the app validates against the repo and rejects anything
   that doesn't match, so invented structure can't slip in.
4. **One pass, more outputs.** The same run can draft conventions (ADR 0018), notes on
   nodes (ADR 0017), and a `CLAUDE.md` / skills that brief the agents launched in step D.
   The map and the agents share one source of context, and structuring a repo for the IDE
   also prepares it for agent work. Each output is a separate file, reviewed separately.
5. **Drift is detected, not silently tolerated.** When projects are added, removed or
   renamed and the file no longer matches, the map shows a quiet hint to re-structure
   (or re-run only for the new parts) instead of going stale.
6. **Testable without tokens.** The fake agent (ADR 0022, step D) gets a "fake structurer"
   scenario that writes a canned file, so the whole flow (run → proposal → review →
   map updates) can be built and tested without spending tokens.

7. **Connecting your model must be near-zero effort** (user, 2026-12-01). One agent
   interface behind which the fake agent, Claude Code and later other providers sit.
   First run: detect what's already there (e.g. `claude` on PATH and logged in) and use it
   with no setup; otherwise one screen to pick a provider and paste a key or sign in, with a
   "test connection" button. Keys go in the OS credential store, never in the repo. The
   user always sees which model a run will use and that it costs tokens; the fake agent is
   the default until a real one is connected.

**Order:** after the performance pass + fit-to-window and the fake agent; it reuses the
step D plumbing. A well-structured map still needs to open fast and fit the screen.

## Alternatives rejected

- **A generic wizard without an LLM.** Asks the user to do the judgement by hand for every
  repo; tedious on 39 projects and still produces only what the user types.
- **LLM on every load.** Slow, costs tokens each time, non-deterministic (the map would
  shift between opens), breaks offline use. Violates "snappy is non-negotiable".
- **Only deterministic heuristics, tuned harder.** Worth doing for the baseline, but names
  and intent ("legacy", "the orders domain") aren't in the reference graph.
- **Store the structure outside the repo (per user).** Loses sharing with the team and
  review through normal git; the file is project knowledge, like `CLAUDE.md`.
