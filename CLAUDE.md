# CLAUDE.md

Concede: a native, open-source IDE for AI-augmented coding.
`docs/VISION.md` is the source of truth for goals, interaction model, pillars, AI rules and
architecture. Design decisions are in `docs/decisions/`.

## Layout

- `crates/concede-core`: all domain logic (decision log, rules, criticality, `ChangeStore`).
- `crates/concede-cli`: `concede` binary and MCP server; thin layer over core.
- `crates/concede-app`: GPUI desktop app; thin layer over core.

## Commands

```sh
cargo build                                  # build everything
cargo test --workspace                       # run tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all                              # format (CI runs --check)
cargo run -p concede-app                     # open the app
cargo run -p concede-cli -- <args>           # run the CLI (binary name: concede)
CONCEDE_UPDATE_SCHEMA=1 cargo test -p concede-core schema   # regenerate docs/schema
```

CLI commands: `log`, `why <file>[:lines]`, `inbox`, `stories`, `map`, `components`, `uses <Type>`,
`review <id> --approve|--reject`, `link`, `run "<task>"` (Claude Code headless, optional agent
team from `.concede/agents.toml`, ADR 0027; `--fake <script>` for the fake agent), `capture` (hook entry point, always exits 0) and
`mcp` (MCP server over stdio).
Read commands take `--json`. Setup for Claude Code is in `docs/capture.md`.

Use `/scratch/` (git-ignored) for throwaway repos and probes. Recreate test data with
`examples/setup-eshop.sh` (eShopOnWeb, the reference codebase) and `examples/try-it.sh`
(small C# sample).

**Handoff:** `plans/prompts/CONTINUE.md` is always the latest prompt to continue from.
At the end of every step, update it and `docs/STATUS.md` and commit them.
When the user says "where are we at" or "let's go", read it, give a short status and start on
its "Next".

Linux needs GPUI's system libraries (see `.github/workflows/ci.yml` for the apt list).

## Working rules

- Show a plan and wait for the user's OK before writing code for each phase.
- Small, reviewable commits with clear messages. Never push, merge or rebase.
- Don't read or write outside this repo.
- Prefer well-known crates. Ask before adding a dependency.
- Write tests for core logic as you go. Run `cargo clippy` and `cargo fmt` before each commit.
- Record design decisions as short ADRs in `docs/decisions/` (context, decision,
  alternatives rejected).
- The user is a senior .NET developer newer to Rust: explain non-obvious Rust choices
  (ownership, lifetimes, async) briefly in commit messages or ADRs, not long chat replies.

## Technical constraints

- Everything is Rust. UI is GPUI only; never copy code from the Zed editor (GPL-3.0).
- Snappy is non-negotiable: no blocking work on the UI thread, heavy work in background
  tasks. Anything over 16 ms on the UI thread is a bug.
- Language intelligence comes from LSP and tree-sitter. No custom parsers.
- All logic lives in `concede-core`. All git access goes through the `ChangeStore` trait.
- GPUI is pinned to a Zed git rev (ADR 0002). Bump rev and `rust-toolchain.toml` together.
