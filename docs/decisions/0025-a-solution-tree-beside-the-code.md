# 0025. A solution tree beside the code

- Status: accepted
- Date: 2026-12-03
- Builds on: ADR 0022 (step B's context panel), 0024 (grouped map).

## Context

Level 4 was only reachable through the map or the Changes list. The user wants the projects
and files beside the code, as in Visual Studio.

## Decision

1. **A tree on Level 4 only**; higher up the map does that job. `ctrl-b` shows or hides it,
   and from a higher level opens Level 4 with the tree on the selected project.
2. **Same groups and names as the map**, then folders and files (folders first). Files are
   what git tracks plus new ones it doesn't ignore; those outside any project go under
   "Other files".
3. **It follows the open file**, however that was opened, and opening a file selects its
   project on the map, so zooming out lands there.
4. **Change marks** roll up: a folder takes the strongest mark inside it.
5. **The keyboard is in the tree or in the code**: `tab` switches, Esc leaves the tree. Left
   became its own action (`step_out`), because in the tree it folds while Esc leaves.
6. **In core the tree is one flat list**, parents first, each node knowing where its subtree
   ends. Rust note: indices instead of parent/child references avoid reference-counted
   pointers, and a folded subtree is skipped with a single jump.

## Alternatives rejected

- **`.sln` folders**: one work repo has nine solution files; the map doesn't read them either.
- **Types and members under a file**: that is Level 3.
- **Creating, renaming, deleting files here**: belongs with the editor (step C).

## Open

- The listing is read with the map: a file added later shows after a restart, until there
  is file watching (live presence).
- Resizing the panel; the Changes list moving into it (step B).
