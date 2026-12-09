# Running agents with `concede run` (ADR 0027)

`concede run` starts Claude Code on a task and shows, live, who is doing what. By default it
is one agent. Add `.concede/agents.toml` and it becomes a team: a lead that hands work to
sub-agents (coder, reviewer, tester, docs, or your own roles), each on its own model.

Needs Claude Code installed and signed in (`claude` on PATH).

## Try it

```sh
concede run --init                          # writes .concede/agents.toml (a coder + a reviewer)
concede run --dry-run "Add a retry to OrderService.Submit"   # see the team and command, start nothing
concede run "Add a retry to OrderService.Submit"             # go
concede run --team solo "Fix the typo in README"             # one agent, for this run only
concede run --model haiku "..."                              # a cheaper lead
concede run --replay .concede/runs/<id>.jsonl --pace 40      # watch a saved run again
```

## What you see

```
▶ Run · team: coder, tester, docs (haiku) · in .concede/worktrees/<id> on branch concede/<id>
  + coder     Implement Cart.remove(name)
    coder     Read shop/cart.py
    coder     Edit shop/cart.py
  ✓ coder     done · 5 tool calls · 7.8k tokens · 8.4s
  + tester    Test Cart.remove(name)
  ! tester    was refused $ make deploy (not in `allow` in .concede/agents.toml)
```

`+` a sub-agent started, `✓`/`✗` it finished, `!` a command was refused. Sub-agents are
indented under the agent that started them. At the end: a table per agent (model, status,
tool calls, tokens, files changed), the cost per model, and where the changes are.

## In the app

Open the app on the repo (`cargo run -p concede-app -- <repo>`). While a run is going, a
panel opens on the right with each agent, its model, what it is doing and what it changed;
`w` shows or hides it (also for the last finished run). On Level 1 every project an agent
touched gets a dot in that agent's colour: filled when it changed files there, a ring when
it only read them. Start runs in a terminal; the app follows the newest one.

Click an agent to see its details: the task it got, its numbers, the files it changed (with
lines added and removed), refused commands and why, its report, and its last steps.

Press `o` (or "View this run on the map" in the panel) to look at the run on every level:
the app switches to the run's worktree, read-only, with what the run changed lit up the
way your own changes would be: on the map, in "show only changed", the Changes list (`g`)
and the code view. A bar on top names the run; `o` again (or a click on the bar) brings
you back to your checkout, where you left it. Clicking a file in the panel opens it in the
run's workspace. Each agent has a colour: its dots mark the projects (Level 1) and types
(Level 3) it changed (filled) or only read (ring), and the files in the Changes list. Click
an agent to focus it: the map then shows only that agent's work. In the code view, a file
one agent changed has its change marks in that agent's colour. `]` and `[` step the focus
through the agents and back to everyone, from the keyboard. A run's workspace is
read-only: its hints leave out the review and edit keys. A run whose worktree was removed
can't be viewed: if it was merged, its changes are in your checkout; if dropped, they're
gone.

## Where the changes go

Each run gets its own git worktree and branch, so your checkout is never touched. When the
run ends, Concede commits what the agents changed on that branch:

```sh
git diff ...concede/<id>          # see the changes
git merge concede/<id>            # keep them
git worktree remove .concede/worktrees/<id> && git branch -D concede/<id>   # drop them
```

The commit includes new files made by commands (`dotnet new`, a script), not only those the
edit tools wrote; ignored files (build output) stay out. A run that changed nothing removes
its worktree and branch. Concede never deletes a worktree with uncommitted files or a branch
with commits: `concede run --prune` removes finished runs that carry no work (after a crash or
Ctrl-C, say) and lists what it kept.

If the repo keeps a Concede decision log (`docs/capture.md`), each sub-agent records its own
decisions, all under one intent named after the run (so the run is one story), and the commit includes them, so `concede why` on the run's branch shows who
changed what and why.

`--here` runs in your checkout instead (nothing is committed then). The run starts from your
last commit, so commit or stash first if the agents need your uncommitted work.

## The config

```toml
team = "pair"              # solo | pair (coder + reviewer) | team (coder + tester + docs) | custom
model = "sonnet"           # the lead's model (haiku, sonnet, opus or a full id)
max_agents = 2             # at most this many sub-agents at once
allow = ["Bash(make test:*)"]   # extra commands agents may run

[[agent]]                  # change a preset's role by name...
name = "coder"
model = "opus"
count = 2                  # up to 2 coders at once

[[agent]]                  # ...or add your own
name = "security"
description = "Checks a change for security problems. Read-only."
model = "haiku"
tools = ["Read", "Grep", "Glob"]
prompt = "Review the change for security problems only. Report each with file and line."
```

Counts and `max_agents` are instructions to the lead, not hard limits; the run says when the
lead went over them. Agents may run builds, tests and read-only commands; anything else is
refused and shown with `!`. Every run's event stream is saved in `.concede/runs/`.
