# 0016. Type-level references from tree-sitter, resolved like C# does

- Status: accepted
- Date: 2026-11-29

## Context

ADR 0015 puts edges first: the architecture level, drift checks, ripple and findings
evidence all need "what uses what". Exact references need an LSP (Roslyn), which is still
deferred. We need a good-enough, deterministic approximation from the tree-sitter parse we
already do, and it must not invent dependencies: a wrong arrow on the architecture level
costs more trust than a missing one.

## Decision

1. **Type-level edges, built with the map.** While walking a type, collect every
   capitalised `identifier` in its base list, signatures and bodies (nested types collect
   their own). After all files are read, resolve each against the map's types and fold
   them into `Edge { from, to, count, sites }` keyed by type **ids**. Each `MapNode` now has
   a stable qualified `id` (`Shop.Orders.Order`, nested `Shop.Orders.Order.Line`).

2. **Resolve like the compiler, and skip what's unclear.** A name resolves to a type in an
   enclosing scope (innermost first), else to exactly one type in a namespace imported by
   the file's `using`s or a `global using`. Ambiguous or invisible names produce no edge.
   Identifiers in a name position (a declaration's own name, the member after a dot) are
   not type mentions. A type and its nested types never get edges to each other
   (containment, not dependency).

3. **`concede uses <Type> [--json]`** prints a type's uses / used-by, to verify the index
   without the app.

## Validation on eShopOnWeb

478 edges in ~75 ms (debug). Rolled up to projects, every cross-project edge is allowed by
a declared `ProjectReference` (directly or transitively), and the picture is the expected
clean architecture: ApplicationCore depends on nothing; Infrastructure, Web and PublicApi
depend on ApplicationCore; BlazorAdmin on BlazorShared. Two declared references show no
code edges (ApplicationCore → BlazorShared; Web → BlazorAdmin, used from `.razor` files we
don't parse) — "declared but unused" is itself a useful Level 1 signal.

## Alternatives rejected

- **A repo-wide unique-name fallback** (resolve a name if only one type has it). Tried
  first; on eShopOnWeb it turned `List<T>` into a Blazor page class named `List`,
  `Results<T>` into a test helper, and calls like `basket.SetQuantities()` into test
  classes named after the method under test. C# can't see types that aren't in scope or
  imported, so the index doesn't either.
- **Member-level call edges.** Needs receiver types (`order.Submit()` → which `Submit`?),
  i.e. type inference; that's LSP territory.
- **Waiting for LSP.** Blocks the architecture level on a .NET SDK and a language server per
  repo; tree-sitter already gives the right shape at type and project level.

## Known gaps

Fully qualified mentions resolve by their last identifier only; `using` aliases and
`using static` are ignored; `.razor` and other non-C# files aren't read; members that share
a type's name (a property `Status` of type `Status`) count twice. All acceptable for
type-level structure; LSP will make it exact.

## Rust note

Edges are aggregated in a `HashMap<(&str, &str), Edge>` keyed by borrowed ids from the
raw mentions, then collected and sorted: the borrows live only inside `resolve_edges`, so
the returned `Vec<Edge>` owns its strings and the map stays immutable afterwards.
