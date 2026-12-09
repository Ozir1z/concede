# Plan: the agent team proof of concept (ADR 0027)

Status: **accepted 2026-12-04; steps 0-4 done 2026-12-05 (proof of concept complete). Frozen at this scope 2026-12-08 (ADR 0029): fixes only.** Chosen with the recommended answers: done now, before editor step 2;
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

## Progress

- **Step 0 done** (2026-12-04): probe confirmed `--agents` with a model per sub-agent and
  `parent_tool_use_id` on sub-agent events. Sub-agents run in the background: each finish
  starts a new lead turn, so one run has several `init` and `result` events; `task_started`,
  `task_progress` and `task_notification` carry type, tokens, tool uses, time and summary;
  the last `result` has cost per model; refusals come as `permission_denied`. Fixture:
  `crates/concede-core/tests/fixtures/claude-code/team-run.jsonl` (scrubbed).
- **Step 1 done**: `concede_core::agent_team`.
- **Step 2 done**: `concede_core::agent_run` (`Run`, `RunEvent`, `AgentRunner`,
  `ClaudeRunner`, `ReplayRunner`).
- **Step 3 done**: `concede run`. Three live runs on `scratch/team-live` (a tiny Python
  repo; recreate it by hand, it is git-ignored): the third, `team = "team"` with a haiku
  lead, ran coder → tester → docs in order with no refusals, committed the result on its
  branch, cost $0.013.

- **Step 4 done**: the app watches `.concede/runs/` and shows the newest run in a panel
  beside every map level (opens by itself while a run is live, `w` toggles), with dots in
  each agent's colour on the Level 1 projects it changed (filled) or read (ring).
  Screenshots checked: a finished eShopOnWeb run (`w`) and a run being written (auto-open).
  Live runs on eShopOnWeb: a sonnet pair run went coder → reviewer → commit ($0.27).
- **Step 5 done** (2026-12-05, after the user tried it and asked to click through): click
  an agent to expand it (task, numbers, changed files with `+N −M`, refusals with why, a
  short plain-text report, files it read, its last 20 steps); click any file (in an agent
  or the Changed list) to open the run's version at Level 4 with the run's diff, under a
  strip "agent run · <branch> · not your checkout · Esc back". The file comes from the
  worktree while it exists (a live run's uncommitted edits included, refreshed as events
  arrive), else from the run's branch; the header now records the run's `base` commit.
  Core: `Run` keeps each agent's `steps`, `run_file`, `run_line_counts`, and `ChangeStore`
  gained `resolve`, `merge_base`, `blob_text`, `diff_commits`. Counts are read on the
  background thread at most every 2 s while live. Screenshots checked on eShopOnWeb
  (expanded coder, file opened), a live team-live run, and after removing its worktree.

## Findings worth a decision later

Both resolved on 2026-12-05 after the user's answers:

- **Haiku safeguard error (`reasoning_extraction`)**: the decision-log text asked agents for
  "your reasoning". It now asks for "a short rationale (why this approach, in a sentence or
  two)", and the MCP parameter is `rationale` (the old name `reasoning` is still accepted).
  Two haiku pair runs on eShopOnWeb then went through cleanly ($0.013 each).
- **Sub-agents record their own decisions** (user's choice): every sub-agent gets
  `mcp__concede__record_decision` and `mcp__concede__why`, the role rules tell it to use
  them, and the lead is told not to repeat them. Verified live: the coder called `why`
  before editing and `record_decision` after.
- Found on the way: the run left the decision files out of its commit (they're untracked
  and no agent wrote them with a file tool). It now commits untracked `.concede/**/*.json`
  too (`is_decision_log_file`). And `alternatives` may be plain strings: a model guessed
  that shape once while Claude Code had deferred the tool's schema.

## Small decisions (taken the user-friendly way, 2026-12-04/05)

- **Runs work in a git worktree on a new branch by default** (`.concede/worktrees/<id>`,
  branch `concede/<id>`), `--here` to work in the checkout. Safe for unattended runs and
  easy to review (`git diff ...concede/<id>`). Next to Claude Code's own `.claude/worktrees`.
- **Concede commits the run's result on the run's branch**, so diff and merge just work.
  Tracked changes plus files agents wrote with edit tools; other untracked files (build
  output a repo forgot to ignore) stay out and are counted. Agents are told not to commit.
- **A run that changed nothing removes its worktree and branch.**
- **Duplicate memory files are excluded**: Claude Code reads `CLAUDE.md` in parent folders
  too, so in a nested worktree the repo's own tracked `CLAUDE.md` / `.claude/CLAUDE.md`
  are passed in `--settings {"claudeMdExcludes": [...]}`. `CLAUDE.local.md` is kept (not
  tracked, so the worktree lacks it). Verified with a live probe.
- **Every role prompt ends with the run's rules** (relative paths, no commits, plain
  commands, report refusals): sub-agents never see the lead's instructions.
- **Presets state an order** (pair: coder → reviewer → one fix pass; team: coder → tester
  → docs). Small lead models otherwise started reviewers early, with placeholder tasks.
- **Default `allow` covers builds, tests and read-only git** for cargo, dotnet, npm, pytest,
  unittest and go. Claude Code already allows read-only commands (`cat`, `ls`, `grep`…);
  a chained command is refused unless every part is allowed, so the live view explains that.
- **The live view prints one line per moment** (like cargo), not a redrawn screen: works in
  any terminal, in CI and when piped. Colour only on a terminal and without `NO_COLOR`.
- **Counts are flagged, not enforced**: the live view and summary say when the lead ran more
  of a role, or more in total, than the config says.
- **Cost is shown per model** (exact, from Claude Code); per-agent cost isn't, because the
  stream's per-message usage is a partial snapshot. Per agent: tool calls, tokens, time.
- **`--replay` doubles as step D's fake agent**: any saved run can be replayed, paced.
- **The app watches runs instead of starting them** (it has no text input until editor
  step 2): start in a terminal, watch in the app. Polls twice a second off the UI thread,
  reading only new bytes.
- **The saved stream starts with Concede's own header line** (`{"type":"concede"}`: task,
  team, branch), so the app and replays show the full task.
- **Agent colours match the CLI's** (lead light grey, then amber, blue, green, purple, orange).
- **Concede's own MCP tools are allowed by default**; **a machine without a git identity**
  gets the run committed as "Concede"; **`tempfile`** became an app dev-dependency (already
  in core and the CLI).

## Known gaps

- Ctrl-C ends the run without the summary.
- A haiku lead sometimes still starts a stray agent; it shows in the live view and summary.
- Worktrees start from HEAD, so uncommitted work isn't seen (the run warns).
- The panel is mouse-only; no keys to move between agents yet. Only the newest run shows.
- In a live team-team run the haiku lead skipped the docs writer and told the user
  "nothing is committed" (Concede commits after the lead ends). Worth a lead-text tweak.

## Not included

Locking files between agents, models from other providers, decision-log entries tagged by
agent, a UI for editing the config.
