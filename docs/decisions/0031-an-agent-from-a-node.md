# 0031. An agent from a node: `i`, MapRun, and a fake agent that really edits

- Status: accepted (plan approved by the user 2026-12-09; built 2026-12-09)
- Date: 2026-12-09
- Follows: ADR 0029 step 5 (step D), ADR 0027 (runs), ADR 0028 (runs as workspaces),
  ADR 0030 (the watcher), ADR 0023 §7 (detect `claude`).

## Context

Agents could only be started from a terminal (`concede run`). The thesis (ADR 0021) needs
agency in front: point at the architecture, say what you want, and watch it land. A demo or
a first try shouldn't need a model or tokens. `ReplayRunner` replays a saved stream but
touches no files, so the map would stay still.

## Decision

- **`i` on the map** opens a one-line prompt for the selected node: a type or member at
  Level 3, or a project at Level 1. While the prompt is open, the root's key context is
  `ConcedeIntent`, where no map key is bound, so every key is text. Tab picks the agent and
  shift-Tab where it works. Enter starts the run, Esc cancels. The key can be moved with
  `bind intent = …`.
- **The task** is the intent as its first line, then the node as context (kind, qualified
  name, project, file and lines, "Start there."). Runs are named after the first line, and
  the panel and run bar show only that line.
- **Which agent:** `$CONCEDE_AGENT` (`fake` / `claude`) if set, else Claude Code when
  `claude` is on PATH, else the fake agent. The prompt always shows which one will run.
- **Where:** in a worktree and branch of its own by default (ADR 0027), or in your
  checkout, where step 4's watcher shows the edits in place.
- **`MapRun` in core** does the whole run, like `concede run`: team, task, worktree,
  follow, commit. The app calls it on a thread of its own, because a run lasts minutes and
  the background executor has few threads. Progress comes back over a std channel that
  the 100 ms live tick drains. Once the run's folder exists and the team watch has read it,
  the run opens as its read-only workspace at the same level and node, restored by name.
- **The fake agent (`FakeRunner`) really edits.** It plays Claude Code's stream format at a
  human pace (800 ms per turn, `$CONCEDE_FAKE_PACE`). It applies `Write`, `Edit` and
  `MultiEdit` in the run's folder by Claude Code's rules (the old text must be there, once
  unless `replace_all`; CRLF files keep CRLF). Paths are made absolute in the run's folder
  and nothing is written outside it. A failed edit is reported in its `tool_result`.
  - It plays one of two kinds of script. A **recorded script** has paths relative to the
    repository (`concede run --fake <file>`; `examples/fake-agent/eshop-stock.jsonl`).
  - A **node script** is made when the run starts, from the node's file in the run's folder:
    Read the file, Grep the name, mark the declaration with `// TODO(fake agent): <intent>`
    (an XML comment in a project file). That works in any repository. The script says
    plainly that it is the fake agent.

## Alternatives rejected

- **Replaying a recorded stream without edits** (`ReplayRunner`): nothing would show on the
  map, and the point is the map following the agent.
- **Only a hand-written eShopOnWeb script:** on any other repository its edits wouldn't
  apply. The node script covers every repository; the eShop script stays as a richer demo.
- **Running the agent on the background executor:** a run blocks for minutes; a dedicated
  thread is cheap and keeps the executor free for reads.
- **A text field widget:** the prompt is one line with the caret at the end, which a few
  lines of key handling cover. The real editor (step 7) brings proper text input.
- **Defaulting to the fake agent even when `claude` is installed:** the prompt always shows
  which agent runs, and Tab switches it. `CONCEDE_AGENT=fake` keeps tokens safe.

## Known limits

- Closing the app during a run ends it (the thread dies with the process). A real `claude`
  child may keep running on its own. `concede run --prune` cleans up what's left.
- One run from the map at a time.
- The fake agent records no decisions and no reads beyond its stream; reads and blind spots
  are step 6.

## Rust notes

`FakeProcess` owns its lines (`std::vec::IntoIter<String>`), so it can be returned as
`Box<dyn AgentProcess>`, which is implicitly `'static`. `MapRun::run` takes
`on_begun: impl FnOnce(&RunSession)`: it is called at most once, so the caller can move a
channel sender into it. The channel message carrying the outcome is boxed. The outcome is
about 400 bytes, and an enum is as large as its largest variant.
