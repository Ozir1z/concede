# 0013. Structure index for the Code Map: tree-sitter, C# first, merged by meaning

- Status: accepted
- Date: 2026-11-25

## Context

Phase 4 builds the Code Map (VISION pillar 2, ADR 0012). Before anything is drawn, core needs
a model of the code's structure: namespaces → types → members, each with the file and lines
where it is declared, so a node can glow for the decisions touching its lines and zoom into
its code. VISION rules out custom parsers ("language intelligence comes from LSP and
tree-sitter"), and the sample codebase is C#.

## Decision

1. **Parse with tree-sitter.** Dependencies: `tree-sitter` 0.27 and `tree-sitter-c-sharp`
   0.24, in `concede-core` only. Both are MIT, widely used, and compile their C sources with
   `cc` at build time (no system libraries). tree-sitter is a parsing library: it doesn't
   touch GPUI's types, so ADR 0008 (raw GPUI) still holds.

2. **A `CodeMap` model in core** (`code_map.rs`): a tree of `MapNode { kind, name,
   locations, children }` plus the files read and per-file `problems`. `locations` is a list
   because one logical node can be declared in several places.

3. **Merge by meaning, not by file.** The map should read like the program, not the folder
   tree:
   - namespaces are flattened to their full dotted name (`Shop.Orders`, also for nested and
     file-scoped forms) and merged across files;
   - types with the same kind and name in one scope merge (`partial class`);
   - members never merge (overloads stay separate);
   - namespaces and types sort by name, members keep source order. The result is
     deterministic, which the map layout (step 2) depends on.

4. **Files come from `ChangeStore::files()`**, a new primitive: tracked files plus untracked,
   non-ignored ones (`git ls-files --cached --others --exclude-standard`). Respects
   `.gitignore`, includes files an agent just created, and keeps all git access behind the
   trait (ADR 0006).

5. **Resilient, synchronous, off the UI thread.** Building is a plain blocking function
   (`CodeMap::build`, `Concede::code_map`); the app will run it on a background task. A
   synthetic 3000-file, 5.7 MB C# repo maps in about 1 s in a debug build.
   Unreadable files and syntax errors become `MapProblem`s, not failures: tree-sitter's
   error recovery still yields the declarations that parse (we also descend into `ERROR`
   nodes).

6. **`concede map [--json]`** prints the index, so it can be inspected without the app.

## Alternatives rejected

- **LSP (Roslyn) document symbols.** Accurate, but needs a .NET SDK and a running server per
  repo before anything appears; too slow and heavy for the first impression. LSP comes later
  for cross-references and blast radius.
- **The grammar's `tags.scm` query.** It yields a flat list of definitions, so we'd still
  rebuild the namespace/type nesting ourselves; a direct walk over a handful of node kinds
  is about as much code and easier to test.
- **Keeping one node per file/namespace declaration.** Simpler, but a namespace spread over
  20 files would appear 20 times; the map is about structure, files are on demand (VISION).

## Rust notes

- `FileOutline<'a>` borrows the file's source bytes (`&'a [u8]`) while walking the syntax
  tree, so node names are copied out only once, as owned `String`s that outlive the parse.
- One `Parser` is reused for every file. `set_language` can only fail on an ABI mismatch;
  instead of `unwrap` (denied by our lints) the parser is an `Option` and a missing parser
  is reported per file.
