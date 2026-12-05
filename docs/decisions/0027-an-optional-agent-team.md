# 0027. An optional, visible agent team

- Status: accepted (proof of concept)
- Date: 2026-12-04
- Builds on: ADR 0021 (live presence, AI without a mascot), 0023 §7 (connecting a model is
  easy), 0024 (show what the AI read and changed). Plan: `plans/agent-team.md`.

## Context

The user wants an orchestrator that hands work to sub-agents (code, tests, docs, review),
made easy and transparent: in a CLI it "always feels so black box". It must be optional, and
so must how the sub-agents are set up: which roles, how many, and which model each uses.

Claude Code (2.1.x) can already do the orchestration: `--agents <json>` defines sub-agents
for one run (prompt, tools, model each), and `-p --output-format stream-json` streams every
message and tool call, with sub-agent messages linked to the call that started them.

## Decision

1. **Off by default.** No config means one agent, the same as step D. A team is chosen per
   repo in `.concede/agents.toml`, or per run with `--team`.
2. **Claude Code orchestrates; Concede configures and shows.** Concede builds the `claude`
   command and the agents JSON, starts it, and turns the event stream into a tree: the lead
   agent, each sub-agent, their tool calls, files touched, turns and cost. Starting the
   process sits behind a trait (`AgentRunner`), so tests replay recorded streams and a later
   runner can start one process per role (true limits, other providers).
3. **Presets plus custom roles.** `solo` (one agent), `pair` (coder + reviewer) and `team`
   (lead + coder + tester + docs). Each role sets name, model (`haiku`, `sonnet`, `opus`,
   `inherit` or a full id), prompt, tools and count. A custom team lists its own roles.
4. **Counts are guidance.** With Claude Code orchestrating, `count` and `max_agents` go into
   the lead's instructions, not a hard limit, and the run view flags an overrun. Hard limits
   need the per-process runner.
5. **Visible by default, detail on demand.** The live view shows one line per agent (role,
   model, what it is doing now, files touched); the full transcript is kept and shown only
   when asked for. Each run's stream is saved under `.concede/runs/` so it can be replayed.
6. **Safe by default.** Runs accept edits but no other permissions unless the config allows
   more tools; `--dry-run` prints the command and agents JSON without starting anything.
7. **TOML for the config** (user agreed): hand-edited, comments allowed. Adds the `toml`
   crate, already in the lockfile through GPUI.

8. **Each sub-agent records its own decisions** (user, 2026-12-05). Every sub-agent gets
   Concede's `record_decision` and `why` tools on top of its role's tools, and a run commits
   the decision files with the code. The lead records only what it decides itself.

Small decisions made while building are listed in the plan with their reasons.

## Alternatives rejected

- **Concede as the orchestrator now** (one process per role): hard limits, parallel runs and
  other providers, but far more to build before anything can be tried. Kept possible by the
  runner trait.
- **Always a team**: costs several times the tokens and is slower for small tasks.
- **Hide the sub-agents and show only the result**: exactly the black box the user wants gone.
- **The lead records decisions for the team**: the lead only sees the sub-agents' summaries,
  so the rationale would be second-hand and attached to edits it didn't make.
- **JSON config**: no new dependency, but clumsy to edit by hand and no comments.
