# Plan: the agent team proof of concept (ADR 0027)

Status: **accepted 2026-12-04** with the recommended answers: done now, before editor step 2;
Claude Code orchestrates (A); TOML config. The user asked for an overnight run: small
decisions take the more user-friendly option and are logged below; big ones wait.

**Goal:** `concede run "<task>"` starts Claude Code with an optional team of sub-agents and
shows, live, who is doing what, on which model, touching which files, at what cost.

## Config: `.concede/agents.toml` (optional)

```toml
team = "pair"              # solo | pair | team | custom; default solo
model = "sonnet"           # the lead's model; default: Claude Code's own
max_agents = 3             # guidance for the lead

[[agent]]                  # custom roles, or overrides of a preset's role by name
name = "tester"
model = "haiku"
count = 1
tools = ["Read", "Grep", "Glob", "Edit", "Write", "Bash"]
prompt = "Write and run tests for the change..."
```

## Steps

0. **Probe** in `scratch/` (git-ignored) on a tiny repo: one headless run with two sub-agents
   on different models. Save the stream as a test fixture. Confirms per-agent models and how
   sub-agent events link to their parent.
1. **Team config in core** (`concede_core::agent_team`): presets, parsing, validation, the
   lead's instructions, the `claude` arguments and the agents JSON. Unit tests.
2. **Run parser in core** (`concede_core::agent_run`): stream lines become a tree of agents
   with status, current activity, tool calls, files touched, turns, tokens and cost. Tested
   against the probe fixture. `AgentRunner` trait: the real one starts `claude`; a replay
   one reads a saved stream (this is also step D's "fake agent").
3. **CLI** `concede run "<task>" [--team …] [--model …] [--dry-run] [--replay <file>]`: a live
   view, one line per agent, then a summary per agent. Saves the stream in `.concede/runs/`.
4. **App**: a team panel at Level 1 and projects lit in each agent's colour as it touches
   them (live presence v1), fed by the same parser.

## Small decisions (logged as they are made)

- (filled in while building)

## Not included

Locking files between agents, models from other providers, decision-log entries tagged by
agent, a UI for editing the config.
