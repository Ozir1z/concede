# 0030. Watch the checkout: one file watcher, classified batches, existing reads

- Status: accepted (plan approved by the user 2026-12-09; built 2026-12-09)
- Date: 2026-12-09
- Follows: ADR 0029 step 4, ADR 0021 (live presence). `notify` approved by the user 2026-12-08.

## Context

Until now only `concede run` workspaces followed edits (their change set was re-read every 2 s
while the run's stream grew). An agent, a terminal or another editor working in the user's
own checkout showed nothing until the app reopened. That is the default case, and the thesis
(ADR 0021) depends on it.

## Decision

- **One recursive `notify` watcher per open workspace**, owned by core
  (`concede_core::watch::RepoWatcher`), started off the UI thread.
- **Classify each path into what it makes stale**, `Refresh { changes, map, inbox }`:
  work-tree files → change set; an added/removed `.cs`, or any `.csproj` / `.sln` / `.slnx`
  change → map; `.git/HEAD`, `index`, `packed-refs`, `refs/**` → change set;
  `.concede/{decisions,captures,events}` → inbox. Other `.git/` internals, `.concede/runs` and
  `.concede/worktrees` are skipped.
- **Debounce:** hand a batch out after 250 ms of quiet, at most 1 s after its first event, so a
  steadily writing agent still updates about once a second.
- **Ignored paths are dropped** with one `git check-ignore -z --stdin` per batch, through a new
  `ChangeStore::ignored` (default: nothing ignored). A build writing thousands of files into
  `obj/` refreshes nothing.
- **The app reuses its reads.** A 100 ms tick drains the channels (memory only) into each
  workspace's stale marks and starts the existing background reads. A map re-read keeps the
  old map on screen and restores the level, selection and tree folds **by name** (indices shift
  when files are added). A project whose heat changed because of a watcher read pulses once.
- If the OS drops events (buffer overflow, rescan flag), everything is marked stale.

## Alternatives rejected

- **Polling `git status` on a timer** (what runs did): costs a git start (120+ ms on
  Windows) every tick even when nothing changed, and is never faster than the timer.
- **Watching only source folders, or filtering by hard-coded `bin/`/`obj/`**: wrong for repos
  with other layouts; `check-ignore` uses the repo's own rules.
- **Re-reading the map on every `.cs` content edit:** a new type in an existing file doesn't show
  until a file is added or removed. Accepted for now. The map read is the expensive one, and
  heat already follows content edits. Revisit with incremental parsing.
- **Classifying on the UI thread:** the classifier is cheap, but the ignore check is a git call.
  All of it runs on the watcher's thread.

## Rust notes

The watcher thread owns its `ChangeStore` (`S: ChangeStore + Send + 'static`, moved in) and
ends on its own when `RepoWatcher` is dropped. Dropping the `notify` watcher closes the
channel the thread waits on. `run_git` now writes stdin on a scoped thread while it reads
stdout. Writing everything first deadlocks once git fills its stdout pipe.
