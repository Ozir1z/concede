# Continue Concede (always the latest handoff)

This file is the **current** handoff prompt. It is updated at the end of every step and
committed, so after `git pull` on any machine you can paste everything below the line into
Claude Code at the repo root and carry on. Older prompts in this folder are history.

*Last updated: 2026-12-05 (end of the overnight run). Done: editor step 1 (ADR 0026), and
the **optional agent team proof of concept, complete** (ADR 0027, `plans/agent-team.md`,
guide `docs/agent-team.md`): `concede run "<task>"` (presets/custom roles, model and count per
role, worktree + branch per run, live view, summary, `--dry-run`, `--replay`, `--init`), and
the app following the newest run (panel, agent-coloured dots on Level 1, `w`). Live-tested on
`scratch/team-live` (tiny Python repo) and `scratch/eshop`.

The two open findings are resolved (2026-12-05, user's answers): the decision-log text asks
for a short "rationale" instead of "your reasoning" (fixed the haiku safeguard error), and
every sub-agent records its own decisions; runs now commit the decision files too.
The user tried it (steps 1–4 of the guide) and asked to click through; done the same day
(agent team step 5 in `plans/agent-team.md`): expandable agents and files that open the
run's version at Level 4. Then a step back against the vision (layered views, the agent as an overlay on all of
them): the panel is a sidecar and a run isn't a change set yet. **ADR 0028 (proposed)** and
`plans/run-overlay.md`: viewing a run = opening its worktree as a read-only workspace, agent
colours on every level, the panel as legend. Accepted; **steps 1-3 done** (several
workspaces; `o` views the newest run on every level, read-only, bar on top; agent colours
on Levels 1/3/4 and the Changes list; the expanded agent focuses the map). Step 4
done too (a viewed live run refreshes). Step 5 done (one intent per run, so a run is one
story). The user tried steps 1-5 ("looks pretty good so far"). **Step 6 done** (2026-12-06:
slim one-line agent rows, details only for the focused agent, `]`/`[` step the focus,
run-aware hints, lead text: reviewer only after the coder, docs always last, don't call
the work uncommitted). The user tried step 6. **Three run-overlay follow-ups done 2026-12-07:**
`.concede/` bookkeeping is kept out of the change set (`strip_concede`); the agent palette
(app + CLI) now skips the amber band so a coder's dot isn't read as change heat (grey lead,
then blue, green, magenta, violet, red); and a committed run no longer reads as uncommitted in
a live view (Concede appends a `committed` line to the run stream so the app re-reads the
committed worktree). **Two run-overlay follow-ups left** (both bigger, see
`plans/run-overlay.md`): Level 3 has no change heat of its own, and a live run doesn't re-read
the map so new files show as types only on a new view. **Next: editor step 2**
(`plans/editor.md`; design notes at the end of this file), then the grouped map's step 6 (Map /
Plan / Code switch). Still open from 2026-12-03: is the `d` lines toggle worth keeping, and is
"may be affected" too wide for `t`?

**Note (2026-12-07):** this Mac's local `main` had diverged from a force-pushed remote (the
remote history was rewritten from another machine); reset local to `origin/main`, nothing
unique lost. If you pull and see a forced update, that's expected across machines here.

Handoff habit (user, 2026-12-05): keep this file current after every step, so a cleared or
summarized context can pick up from it alone.**optional agent team** (ADR 0027, `plans/agent-team.md`, user guide `docs/agent-team.md`):
steps 0-3, i.e. `concede run "<task>"` with presets/custom roles, a model and count per role,
a worktree + branch per run, a live view, a summary and replay. Tested live three times on a
scratch repo. **Next: agent team step 4, the team in the app** (panel + agents' colours on the
map), then editor step 2 (`plans/editor.md`; notes at the end of this file), then the
grouped map's step 6. Overnight rule from the user: small decisions go the user-friendly way
and are logged in the plan; big ones wait. Still open from 2026-12-03: is the `d` lines toggle
worth keeping, and is "may be affected" too wide for `t`?**optional agent team** (ADR 0027, `plans/agent-team.md`): an orchestrator with
sub-agents, roles/models/counts configurable, transparent instead of a black box. **Next: the
agent team steps 0-4 in `plans/agent-team.md`** (overnight run: small decisions go the
user-friendly way and are logged in the plan). Then editor step 2 (`plans/editor.md`: the
editing surface; notes in this file's editor section), then the grouped map's step 6. Still
open from 2026-12-03: is the `d` lines toggle worth keeping, and is "may be affected" too
wide for `t`?**editor step 1, the text buffer in core**
(`concede_core::text_buffer::TextBuffer`, 30 tests including a random-edit/undo-all byte check).
**Next: editor step 2 in `plans/editor.md`, the editing surface at Level 4** (GPUI
`EntityInputHandler`, caret, selection, mouse, scroll-follow, own key context). Step 2 needs
UTF-16 offsets over the whole text for the input handler; add a per-line prefix sum to the
buffer if converting by walking the lines is too slow on a 20k-line file. Then steps 3-7, then
the grouped map's step 6 (Map / Plan / Code switch). Still open from 2026-12-03: is the `d`
lines toggle worth keeping, and is "may be affected" too wide for `t`?*

**Privacy (user, 2026-12-03): publish nothing from the user's work.** No employer, client,
product, project, file, branch or person names from the work repos in code, tests, docs, commit
messages or screenshots; use made-up names (`Acme`). Check the commits before any push.

**When the user says "where are we at" or "let's go":** say in a few lines what's done, what's
next and anything open, then start on the first step under "Next".

---

We're building **Concede**, a free, open-source, native IDE for AI-augmented coding, in Rust
with GPUI. Read these first, in this order; they are the source of truth:

1. `CLAUDE.md`: commands, layout and working rules (follow them).
2. `docs/VISION.md`: goals, principles, interaction model (zoom levels), the ten pillars,
   docs and whiteboard, mission control, extensions. **Amended 2026-11-30 (ADR 0021).**
3. `docs/STATUS.md`: what's done per phase and the re-planned roadmap.
4. `docs/decisions/`: ADRs 0001–0027 (**0027**: optional agent team; **0026**: the Level 4 editor; **0024**: the IDE extends the AI; **0022**: IDE you can work in; **0023**: LLM-structured repos). Most relevant now: **0021** (real-time agency: live
   presence, Level 1 as a lens, the change set as the spine, AI without a mascot), **0015**
   (zoom levels, contract, findings, workspaces), **0016** (type-level edges), **0017**
   (extensions: facts on nodes, MCP-first), **0018** (conventions, docs, whiteboard),
   **0019** (architecture level + layout engine) and **0020** (readable Level 1, level
   templates, the snapshot loop).

## The point

AI writes most of the code now; with two or three agents running, people stop reading it
and lose the architecture, the art of problem solving — and their *presence*: the loop is
prompt → spinner → a pile of files you never watched take shape. Concede turns coding back
into a **continuous visual act with agency in front**. The thesis, now the knife that keeps
scope honest (ADR 0021), is four things at once: **agency** (human decides and steers),
**visual** (a place you navigate, not a wall of diff text), **real time** (you watch the
work happen), and **no context switch** (model and code in one surface, never a terminal
beside it).

Zoom levels are levels of thinking (0 Portfolio, 1 Architecture, 2 Story, 3 Structure, 4
Code); the human decides at 0–2, agents work at 4. Two things anchor the product: the
**decision log** (which intent produced which change, recorded at write time) and **live
presence** (a model's work shows on the map in real time off the hook stream — pillar 10,
the "oh wow"). The map and live presence *are* the product; everything else earns its place
by feeding that loop.

## Where we are (all on `main`)

- Phases 0–3 done: decision log (core + CLI + MCP), GPUI shell with story inbox and
  keyboard-first review, basic code mode, change stories.
- Phase 4 (Code Map), done so far:
  - Step 1: `CodeMap` structure index with tree-sitter (C#), `concede map [--json]`.
  - Step 2: the map view (namespaces → type cards → member rows), read on a background
    task, tree navigation, `v` toggles Map ⇄ Stories, semantic zoom for big maps. Per
    ADR 0015 this is **Level 3**, not the home.
  - Step 3: type-level edges resolved by scope and `using`s (`CodeMap::edges`, stable node
    ids), `concede uses <Type>`. On eShopOnWeb the project roll-up matches the declared
    clean architecture with no false cross-project edges. `j`/`k` work in both keymaps.
  - Step 4: **Level 1 is home** (`arch_view.rs`). Components from `.csproj`
    (`concede components`) with Declared / Transitive / Undeclared / DeclaredUnused deps;
    the layered layout engine in core (lanes for long edges, `route_edges`); the fact seam;
    per-repo state in `Workspace` (`workspace.rs`, with `ZoomLevel`). j/k select a project,
    Enter/double-click zooms into its Level 3 cards, Esc at the top zooms back out.
  - Design round (ADR 0020): Level 1 draws the declared skeleton + undeclared uses, tests
    in one *Tests* box, layers from structure only, merged ports, two-line labels.
    Templates: Level 0 portfolio (`levels.rs`; Esc at the top of Level 1), Level 2 story
    lens (`s`), Level 4 read-only code. A level bar under the header shows where you
    are and jumps on click; double-click = Enter everywhere; on Level 3 Enter or
    double-click on a class or member opens its code (`l`/→ still step into members);
    mouse back = Esc.
  - **Step 5a done (ADR 0021): the change-set core** (`concede_core::change_set`). A
    `ChangeSet` of changed line-spans projects onto `CodeMap` nodes by line overlap (heat
    aggregates member → type → namespace) and onto components by file ownership, both
    through the fact seam (`ChangeFacts` is a `FactProvider`; keys `FACT_CHANGED_LINES`,
    `FACT_UNREVIEWED`). `Concede::working_change_set()` builds one from git working-tree vs
    HEAD (current lines, unreviewed, no story). Unit + end-to-end tested.
  - **Step 5b in progress — Level 1 heat done, loading screen, perf fix:**
    - **Level 1 heat rendered.** `map_view::ChangeHeat` (component + node roll-up) is built
      on the map's background task from `working_change_set()`; `app/heat.rs` turns a `Heat`
      into a subtle tint (border = *changed at all*, background intensity = *how much*,
      sublinear & capped; amber = unreviewed). `arch_view` tints each box when no story lens
      is active (the lens owns the colour), and the change spine gets its own slim amber line
      in the Level 1 bar ("N lines changed across M components"). `app/heat.rs` is unit-tested.
      Went **direct** (not through `Facts`) so the reviewed/unreviewed split survives; the
      `ChangeFacts` provider stays the seam for extensions/live presence.
    - **Perf (important):** `ChangeStore::working_tree_changes` gets the whole working tree in
      one `git diff -U0 HEAD` (parsed per file by `change_store::parse_file_hunks`) plus
      untracked files read directly — not ~4–5 git spawns per file. eShop load went ~5 s → ~30
      ms, and it stopped writing a blob into `.git` per file. `working_change_set()` now calls
      it. Tested in core.
    - **Loading screen:** `app/main.rs::flame_loading` — a 3-wide pixel flame whose squares
      blink independently (`AnimationExt`/`with_animation`, out-of-phase sines on opacity) over
      a line that cycles every 3 s. Shown whenever `MapState::Loading`. `CONCEDE_SLOW_LOAD=ms`
      (background sleep, dev-only) holds it so the flame can be judged.
- Vision round (ADR 0021): live presence is pillar 10; Level 1 becomes a *lens* (project /
  domain / layer); the change set is the spine across levels; AI is in-context at every level
  with no mascot; external-tracker (Jira/DevOps) stories via an MCP extension, lean.
- Tests green (`cargo test --workspace`: ~123 core), clippy and fmt clean.

## Open items from the user

- **Hands-on check: done 2026-12-01** on a real 9-project work solution (Windows). Liked the
  map; wants it to feel like an IDE: see branch changes and diffs, select/edit code at
  Level 4, keep context while zooming, launch agents. → ADR 0022.
- **The user's real repos** live in `C:\dev` on the Windows laptop (their employer's .NET
  solutions). Browsing in place is fine (the app only reads); agent sessions go on clones in
  `scratch/` or a branch with `.concede/` in `.git/info/exclude`.
- **Real agent stories on eShopOnWeb** (user runs these; not done yet as of 2026-11-30,
  `scratch/eshop` on the Linux box was freshly recreated for it): run 2–3 Claude Code
  sessions in `scratch/eshop` (e.g. order cancellation; stock per catalog item; a discount
  code) with `target/debug` on PATH, then check `concede stories` / `concede inbox`. Ask
  the user how it went; fix capture problems first. Step 5 needs these stories.

## Performance pass: done 2026-12-02 (awaits the user's hands-on check)

Timings on the three work repos, debug build, before and after:

| | Before | After |
|---|---|---|
| Open code at Level 4 | 1-2 s (user's estimate) | 2 ms read, marks included (20k lines: 7 ms) |
| Change set | 2.3-5.6 s | 0.9-1.4 s (target under 1 s **missed**) |
| Map | 0.7-1.8 s | 0.4-1.6 s |
| Worst frame, Changes list | 22 ms | 8 ms |
| Worst frame, Level 3 with 417 types in one namespace | 127 ms | 27 ms (release 23 ms, **over 16**) |

What to know before touching it:

- A git process start costs 120+ ms here and starts queue (std's lock around CreateProcess).
  One that starts while the app reads every source stalls for seconds, so `let_git_start`
  holds bulk reads (Windows only, at most 1 s) until pending starts are through. Cause not
  proven (antivirus is the guess). It took the 21-project repo's change set from 3.3 s to
  about 1.2 s (0.85 s in an experiment that held all reading back) and can delay the map
  by up to ~0.5 s.
- `BranchDiffs` keeps both layers' hunks; `is_stale` (modified since, or other size/time)
  triggers one fresh change set read when a file is opened. An edit while the file stays
  open isn't noticed: that needs file watching (live presence). Neither is a commit or
  branch switch until something triggers a read.
- The frame log used to time only the element build; it now covers layout and paint.
- Still over budget: the **first** Level 3 frame of a big project (release: 23 ms for 462
  types, 17 ms for 335); later frames are 3-6 ms. Fix by drawing only the chips in view.
- Getting the change set under 1 s probably means reading git in-process (`gix`): a new
  dependency, so ask first.
- Level 3 now draws crowded namespaces as chips; the user hasn't given a verdict on the look.
- Small wording bug: the Level 1 bar says "37 files uncommitted ... across 0 components" when
  no changed file belongs to a project.

## Driving the app from a script: done 2026-12-02

- `keys=j,j,u,n` in the snapshot tokens presses keys through the app's own dispatch, waits for
  reads in between and prints the state (selection, scroll, layer, change n/m) to stderr. The
  review and code mode keys really write, so use them on scratch clones only.
- `examples/snapshot.ps1 ... -Drag x1,y1,x2,y2` posts mouse messages to the Concede window
  only (GPUI accepts them; no focus or pointer needed). Screenshot pixels. Run several
  arguments through `pwsh -Command`, not `-File` (which can't pass the array).
- Test repo with both layers in one file: a scratch clone of a .NET repo (remote removed) on a
  branch with one commit and one uncommitted edit in the same file.
- Checked: `j`/`k` scroll the 43-project map sideways and `u` redraws a file's marks in place;
  both already worked. Fixed: a map taller than the window hid its top row (negative auto
  margin on the cross axis; hence the `centred` wrapper); dragging a scrollbar reset the other
  axis and cleared the Level 1 selection; a drag released outside the window stayed stuck.
  That last fix is by reading: the script can't see a drag that is still held.
- Don't hand the user checks Claude can do itself.

## Next: the grouped map (ADR 0024)

**Plan (2026-12-02).** The user answered "yeah" to it and didn't go into the questions, so the
recommended answers stand; mention them when starting, in case they want otherwise: the
grouped map *replaces* the layered one, and `.sln` solution folders are *not* read for now
(one work repo has nine solution files). Commit each step; screenshot from step 2 on.

1. **Groups in core: done 2026-12-03** (`concede_core::groups`, `ComponentMap::groups()`,
   printed by `concede components`, `groups` in its `--json`). The rules, as built: test
   projects → *Tests*; a folder shared by two or more non-test projects, one level deeper for
   a broad one (`Tools/Sync/*` → *Sync*; a lone tool falls back to *Tools*; `src` never counts);
   a shared name prefix beyond the repo's common one, which tolerates outliers; leftovers by
   position, *Apps* or *Shared*, ignoring undeclared uses (often just two types with one name).
   Printed on the four work repos and it reads well there. A referenced project that runs on
   its own (web/worker SDK, executable output) is an *App* (user, 2026-12-03). The work repos'
   `Server` projects are plain libraries, so they stay in *Shared*. Folder groups keep their
   full folder name (user agreed), and the grouped map replaces the layered one (user agreed). `architecture.toml` (ADR 0023) later fills the same
   structure. Also fixed: projects built with `MSTest.Sdk` weren't recognised as tests.
2. **Layout: done 2026-12-03, restyled the same day to the mockup** (user agreed;
   `concede_core::flow`, drawn by `arch_view.rs`). Equal-width cards fill the width, one column
   of one-line rows per card: short name (`ComponentMap::short_names`) left, one tag right
   ("changed" with a solid 2px amber edge, quiet "on branch"). Vertical scroll only, `j`/`k` in
   reading order. Not there yet because the data isn't: purposes per group (ADR 0023),
   "opened" / "never opened" / why (reads capture, step D).
3. **Selection marks and details panel: done 2026-12-03.** Tags "used by it" / "depends on it" /
   "both ways" (the mockup's "uses this" read the wrong way round). A 320px panel on the right
   names state, uses and used by; its names are clickable. Undeclared uses are a red dot on the
   row, counted in the bottom bar and listed apart in the panel; they never count as a relation,
   a selection tags them "undeclared".
4. **Lines as a toggle: done 2026-12-03**, brought forward: `d`, off by default, straight from
   box to box. They cross other boxes and get busy on a 39-project repo; the user to judge.
   Undeclared uses there are often two types with one name, so the red dots overstate.
   **Solution tree beside the code: done 2026-12-03** (user's request, ADR 0025;
   `concede_core::file_tree`, `tree_panel.rs`). `ctrl-b` on the map opens it on
   the selected project; the level bar's Code step works from anywhere.
5. **"Show only this task": done 2026-12-03** (`t`, or the button in the level bar). Level 1
   shows only changed projects (under the `u` layer), Level 2 only what the story touches or
   may affect; groups say "N not involved". The ripple no longer follows undeclared uses.
   Asks the user: is "may be affected" through others too wide for the filter?
6. **Map / Plan / Code switch** in the header, same selection; Plan is an empty state until the
   agent step. Fix the "across 0 components" wording here.

Background: Level 1 as named groups of projects that wrap to the window (rule-based groups until the
model proposes better, ADR 0023), "uses / depends on" marks on the selected project, lines
as a toggle (off), an always-on badge for undeclared dependencies, "show only this task",
and the Map / Plan / Code switch. Then rapid look iteration with the user
(`examples/snapshot.ps1` after each tweak), then reads capture + the fake agent.

**Design direction agreed 2026-12-02 (ADR 0024):** Map is home, Plan and Code one switch
away with the same selection; show what the AI opened (quiet), what has to change, what
changed, and what's affected but never opened. Mockups are linked in the ADR; the grouped
40-project map is approved. The AI waits at the plan only for big tasks or critical code.
Step D must also capture reads, and the fake agent should emit reads, a plan, edits and one
blind spot.

## Then: "IDE you can work in" (ADR 0022)

Order A → D → C → B (user may swap C ahead of D). See ADR 0022 for each step.

- **A. Branch change set + inline diff + Changes list — done and tested** (43dbefd,
  c85ddff, df59d9e two layers, 1105472 load time). Open questions for the user: should
  non-code files (`plans/*.md`) be grouped separately or hidden in the Changes list? Default heat = merge-base with the
  default branch (`origin/HEAD`, else `main`/`master`) to the working tree, one `git diff`;
  fallback uncommitted-vs-HEAD on the default branch. Level 4 shows added/changed lines in
  the gutter and removed lines as ghost rows; a Changes list opens each changed file.
- **D.** Agent from a node: in-context prompt → Claude Code headless → live heat + capture.
  **Start with a fake agent** (user's request, 2026-12-01): `concede fake-agent <scenario>`
  edits files in a scratch repo at a human pace and records decisions through the same
  capture path as Claude Code, so the whole flow (agent starts → edits land live → story in
  the log → review) can be exercised without spending tokens. Real Claude Code then slots in
  behind the same interface.
- **LLM-structured repos (ADR 0023)**, right after the fake agent, reusing D's plumbing:
  a headless run proposes `.concede/architecture.toml` (groups, layers, names, purposes),
  plus conventions, node notes and agent skills/`CLAUDE.md`; the app only reads the file
  (no model on load), validates it against the repo, shows it as a reviewable proposal,
  and hints when it drifts. Test it first with a "fake structurer" scenario.
- **Connecting your model must be really easy** (user, 2026-12-01; ADR 0023 §7): one agent
  interface (fake / Claude Code / others), auto-detect an installed and logged-in `claude`,
  else one setup screen with test-connection; keys in the OS credential store. Design this
  into step D's agent interface from the start.
- **C.** Real editor at Level 4 (selection, undo/redo, tree-sitter highlighting, save).
- **B.** Context panel: the solution tree is there (ADR 0025); left is the Changes list in it.

## Paused: rest of Phase 4 step 5b (Level 1 heat already done — see above)

**This is a GUI step: build it with the app running (the user can launch it) and show a
screenshot early; the user cares about the first impression.** Show a plan and wait for the
user's OK before writing code. Keep heat subtle. **Note: snapshots are Linux/KDE only; on the
user's macOS the user runs the app and reports.** What's left of 5b:

- **Level 3 tint (next).** Tint type cards / member rows / namespace headers by **node** heat.
  `ChangeHeat` already has component heat; add node heat back (it was trimmed from commit 1 to
  stay clippy-clean — re-add the `nodes: BTreeMap<String, Heat>` field + a `node(id)` accessor,
  filled from `changes.node_heat(&code)` in `map_view::load_map`). Reuse `heat::heat_bg` /
  `heat_border` keyed by `MapNode.id`. Add a "N changed" note to the Level 3 breadcrumb.
- **Level 4 change spans.** `levels::code_view_for` already highlights the zoomed node's lines;
  also mark the working change set's spans for that file in amber (thread the spans in from
  `Loaded`). Selecting a hot node already opens its code (ADR 0020).
- **Rewire the story lens** (own mini-design first; ADR addendum). `ArchModel::lens` in
  `arch_view.rs` is component-level and **file-count** based — move it onto the core projection
  so it's line-accurate and works at Level 3. Build a *story-attributed* `ChangeSet` in core:
  map each story's recorded hunks → current lines via `linemap`/`why`, tag each span with its
  story + review state. Then heat and lens share one source, and reviewed spans read cool while
  unreviewed read amber (`heat.rs` already has `WARM`/`COOL`).
- Keep it cheap: compute in the background with the map. Anything over 16 ms on the UI thread
  is a bug.

**Heat design already set (don't relitigate):** border = *changed at all*, background
intensity = *how much* (sublinear, capped ~33%); amber = unreviewed. Tunables live in
`app/heat.rs` (`MAX_BG_BLEND`, `BORDER_BLEND`, `SATURATION_LINES`). The user liked this. The
bottom-bar change info is its **own slim line** (not crammed into the structural row).

Then **5c:** ripple heat along edges to dependents and tests at every level (generalise the
lens's existing ripple).

## After step 5: live presence (the "oh wow"), pulled forward

Per ADR 0021 the prototype path now puts **live presence before the contract**:

- **Live presence v1:** turn the capture path into a **watched event bus** — the app
  file-watches `.concede/` and the worktree (the Phase 2 file-watching deferral), rebuilds
  the change set incrementally, and animates the heat from step 5 as edits land. Then give
  each concurrent agent its own colour → Level 0 mission control.
- Then **Level 1 lenses** (the layer lens is nearly free; the domain lens needs declared
  domains, so it rides in with the contract), **Phase 5** Architecture Contract (with
  domains + conventions) and **Phase 6** Findings, then **Extensions** (external-tracker
  stories + the in-context AI model client live here), docs and whiteboard (ADRs 0015–0018).

Possible polish (only if the user asks): fit-to-window / semantic zoom for 50+ projects,
expanding the Tests box, Level 3 restyle to match Level 1, keyboard spatial navigation.

## Setting up on a fresh machine

- **Toolchain:** rustup, pinned by `rust-toolchain.toml`. If the Bash tool can't find
  `cargo`, prefix commands with `export PATH=$HOME/.cargo/bin:$PATH` (it runs a non-login
  shell).
- **Windows shell:** the Bash tool needs `export PATH="$USERPROFILE/.cargo/bin:$PATH"`. Long
  heredocs fail there: write a script to `scratch/` and run it.
- **Windows:** Visual Studio (or Build Tools) with the "Desktop development with C++"
  workload (MSVC + Windows SDK), then `winget install Rustlang.Rustup`. In PowerShell set env
  vars with `$env:CONCEDE_FIXTURES=1; cargo run ...`. First build ~10 min.
- **macOS:** the GPUI app needs Apple's Metal Toolchain. **Linux:** GPUI's system libraries
  (apt list in `.github/workflows/ci.yml`).
- **Test data** (`scratch/` is git-ignored, so recreate it):
  - `examples/setup-eshop.sh`: eShopOnWeb (MIT) in `scratch/eshop`, pinned commit, hook +
    MCP config. The reference codebase.
  - `examples/try-it.sh`: the small C# sample in `scratch/sample`.
- **Run:** `cargo run -p concede-app -- <repo>`; `CONCEDE_FRAME_TRACE=1` logs whole-frame
  times and the map / change-set read times.
- **Screenshots on Windows:** `./examples/snapshot.ps1 <repo> scratch/shot.png "<tokens>"`
  (captures only the Concede window; tokens as `snapshot.rs`, plus `changes`, `change=<n>`).
  Use it to check UI work yourself before handing it to the user.
- **Design iteration (Linux/KDE):** `examples/setup-shapes.py` makes `scratch/shapes/{tiny,
  tangled,enterprise}`; `examples/snapshot.sh <repo> <out.png> "<tokens>" [WxH]` screenshots
  the app in a state (`select=Web zoom`, `lens=1`, `portfolio`, `code`) inside a private
  invisible KWin session. Never screenshot the user's real desktop. The user watches the window and reports what they see; they
  care about the first impression, so show progress early.

## GPUI gotchas (pinned Zed rev c016f436) — don't rediscover these

- Scrollable elements need `.id(...)` before `overflow_*_scroll`.
- Scroll geometry is known only after a layout (`ScrollHandle` reads the previous frame);
  the view draws one extra "primed" frame. Use `on_scroll` + `cx.notify()`.
  A `cx.notify()` during a draw is dropped: use `cx.on_next_frame`.
- `uniform_list` draws only the rows in view; its rows need `w_full()` or they shrink to
  their text.
- Don't recreate a `ScrollHandle` under the same element id; reuse it and `set_offset`.
- Keyboard = `actions!` + `KeyBinding` under a key context, `on_action` on a
  `track_focus`'d root. Code mode switches the context to `ConcedeCode` (ADR 0009).
- No per-side border colour; `Pixels` wraps a private f32 (`f32::from(p)`).
- Background work: `cx.spawn(async move |this, cx| …)` awaiting
  `cx.background_executor().spawn(…)`; `this` is weak, `update` fails harmlessly.
- An element's laid-out bounds: a `canvas(prepaint, paint)` child; prepaint gets the final
  bounds (used for scroll-into-view in `map_view.rs`; use it for arrows too).
- Big maps: a frame builds every element; keep element counts bounded (semantic zoom, ADR
  0014). Anything over 16 ms on the UI thread is a bug.
- Looping animation: `element.with_animation(id, Animation::new(dur).repeat().with_max_fps(n),
  |el, delta| …)` (blanket `AnimationExt`; `delta` is 0→1). It schedules its own frames, so the
  whole app re-renders while visible — use it only for transient UI (e.g. the loading flame),
  not steadily behind the map. `.opacity(f32)` is on `Styled`. See `flame_loading` in main.rs.
- Never copy code from the Zed editor (GPL-3.0). Build on GPUI only.

## Working rules (short; full list in CLAUDE.md)

- Plan first, wait for the user's OK per step. Small commits; brief Rust notes for the user
  (senior .NET dev, newer to Rust) in commit messages or ADRs.
- Never push, merge or rebase unless the user says so. Ask before adding a dependency.
- Record design decisions as ADRs. `cargo clippy` and `cargo fmt` before each commit.
- **At the end of each step, update this file (`plans/prompts/CONTINUE.md`) and
  `docs/STATUS.md`, and commit them**, so the next session can always continue from here.

## Editor step 2 design notes (2026-12-04, before the agent-team detour)

Worked out while reading the code, not built yet:
- Keep `uniform_list` for scrolling; build rows with `cx.processor(|this, range, window, cx| …)`
  so rows read the `TextBuffer` in `CodeView` directly (no cloning the text per frame).
- Each row: the gutter divs as today, plus a small custom `Element` that shapes its line
  (`window.text_system().shape_line`), paints selection and caret, and records its bounds and
  `ShapedLine` in a per-frame `Rc<RefCell<…>>` cache on `ConcedeRoot` for mouse hit-testing and
  the IME's `bounds_for_range` / `character_index_for_point`.
- `impl EntityInputHandler for ConcedeRoot` (in a new `editor.rs`), registered each frame from a
  `canvas()` over the code area with `window.handle_input(&editor_focus, ElementInputHandler::new(bounds, cx.entity()), cx)`.
  UTF-16 offsets over the whole text (lines joined by one `\n`): add per-line UTF-16 prefix sums
  to `TextBuffer`, invalidated from the first edited line.
- Tabs: shape a display string with tabs expanded to the indent width; map columns both ways
  (pure helper in core, tested).
- Rows keep `number` but take numbered rows' text from the buffer. Add a line-change journal to
  `TextBuffer` (`take_line_changes() -> Vec<(first_line, old_count, new_count)>`) and apply it to
  the rows so ghost rows and marks shift with edits until step 5 diffs properly. The buffer has
  a trailing empty line for a final newline; `build_rows` (via `content.lines()`) doesn't: add it.
- Contexts: while editing the root reports `ConcedeEditing` (no bindings), the code area
  `track_focus(&editor_focus).key_context("Editor")` with editor actions (moves, select-moves,
  word moves, backspace/delete, enter, tab, home/end, page up/down, Esc = stop editing).
  Typed text arrives through the input handler. Enter (not in the tree) or a click starts
  editing; clicking the tree stops it.
- A change-set refresh must not reload over a modified buffer (skip it until step 4's per-file
  unsaved store).
- GPUI's `examples/input.rs` is Apache-2.0 (the gpui crate's LICENSE-APACHE); fine as an API reference.
