//! Following an agent run live (ADR 0027).
//!
//! Claude Code's `--output-format stream-json` prints one JSON event per line. [`Run`] folds
//! those into a tree of agents: the lead, every sub-agent it starts (and any they start),
//! with what each is doing now, the files it read and changed, its tool calls, tokens,
//! denials and final report. [`Run::apply_line`] also returns [`RunEvent`]s, the moments a
//! live view prints.
//!
//! Unknown events and fields are skipped, so a newer Claude Code doesn't break a run.
//!
//! [`AgentRunner`] starts a run: [`ClaudeRunner`] starts `claude`, [`ReplayRunner`] reads a
//! saved stream (tests, demos), [`FakeRunner`] plays a script and makes its edits (the fake
//! agent of step D).

mod fake;
mod files;
mod process;
mod session;
mod stream;
mod target;

pub use fake::*;
pub use files::*;
pub use process::*;
pub use session::*;
pub use stream::*;
pub use target::*;

#[cfg(test)]
mod tests;
