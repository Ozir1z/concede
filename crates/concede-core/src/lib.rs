//! Concede core library.
//!
//! All domain logic (decision log, rules, criticality, change store) lives here.
//! The CLI and the app are thin layers on top of this crate.
//!
//! The decision log (ADR 0005) is a directory of immutable JSON records:
//! [`Decision`]s explain changes, [`Event`]s record reviews and commit links, and
//! [`Capture`]s are raw changes seen by editor hooks (ADR 0007). [`Store`] reads and
//! writes them; [`Log`] answers questions about them. [`Concede`] is the entry point
//! that ties them to version control through a [`ChangeStore`] (ADR 0006).
//!
//! [`CodeMap`] is the structure index behind the Code Map (ADR 0013): namespaces,
//! types and members parsed with tree-sitter.

pub mod agent_run;
pub mod agent_team;
pub mod blind_spots;
pub mod change_set;
pub mod change_store;
pub mod code_map;
pub mod components;
mod concede;
pub mod editor;
pub mod error;
pub mod facts;
pub mod file_tree;
pub mod flow;
pub mod git;
pub mod groups;
pub mod highlight;
pub mod hooks;
pub mod id;
pub mod line_diff;
pub mod linemap;
pub mod log;
pub mod model;
pub mod reads;
pub mod save;
pub mod schema;
pub mod store;
pub mod text_buffer;
mod validate;
pub mod watch;

pub use agent_run::{
    AGENT_VAR, AgentKind, AgentProcess, AgentRunner, AgentState, AgentStatus, ClaudeRunner,
    Cleanup, FAKE_PACE, FAKE_PACE_VAR, FakeRunner, MapRun, MapRunEnd, NodeTarget, Pruned,
    ReplayRunner, Run, RunEvent, RunExit, RunFile, RunFileSource, RunHeader, RunOutcome, RunPaths,
    RunSession, RunTail, Step, StepKind, choose_agent, claude_installed, committed_line,
    default_agent, denial_hint, duplicate_memory, fake_pace, follow_run, is_decision_log_file,
    latest_run, node_script, prune_runs, run_base, run_file, run_id, run_line_counts, run_slug,
    shorten, task_prompt,
};
pub use agent_team::{ClaudeCommand, Preset, Role, Team, TeamError, TeamFile, TeamOverrides};
pub use change_set::{
    BranchChanges, BranchDiffs, ChangeBase, ChangeFacts, ChangeSet, ChangeSpan, FACT_CHANGED_LINES,
    FACT_UNREVIEWED, Heat,
};
pub use change_store::{BranchBase, BranchDiff, ChangeStore, DiffHunk, FileDiffs, WorktreeCleanup};
pub use code_map::{CodeMap, Edge, Language, Location, MapNode, MapProblem, MapStep, NodeKind};
pub use components::{Component, ComponentEdge, ComponentMap, DepStatus, redundant_edges};
pub use concede::{
    Concede, FileLines, FileRef, LinkOutcome, MappedHunk, NewCapture, NewDecision, ReviewOutcome,
    Target, UNCONFIGURED_RULE, Why, WhyEntry, WhyRecord,
};
pub use editor::{EditorCommand, editor_command, open_in_editor};
pub use error::{Error, Result, ValidationError};
pub use facts::{
    FACT_DEPENDENTS, FACT_DEPENDS_ON, FACT_TYPES, Fact, FactProvider, Facts, StructureFacts,
};
pub use file_tree::{FileTree, TreeKind, TreeMark, TreeNode};
pub use flow::{Flow, FlowOptions, FlowRect, flow};
pub use git::GitCli;
pub use groups::{Group, GroupRule};
pub use id::{CaptureId, DecisionId, EventId};
pub use linemap::{MappedRange, Mapping};
pub use log::{
    CaptureHit, DecisionHit, DecisionState, Inbox, Log, SessionGroup, Story, StoryKey, StoryReview,
    StoryStatus,
};
pub use model::{
    AgentInfo, Alternative, BlobId, Capture, Change, CommitId, Decision, Event, EventKind, Hunk,
    LineRange, RepoPath, ReviewStatus, SCHEMA_VERSION, Source,
};
pub use save::{FileStamp, SaveError, save_file};
pub use store::{DATA_DIR, LoadWarning, Loaded, Store};
pub use text_buffer::{Indent, LineChange, LineEnding, NotText, Pos, Selection, TextBuffer};
pub use watch::{Refresh, RepoWatcher};

/// The product name shown in the UI and CLI.
pub const PRODUCT_NAME: &str = "Concede";

/// The version of the core library, taken from the workspace version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A short identification string, e.g. `"Concede 0.1.0"`.
pub fn product_banner() -> String {
    format!("{PRODUCT_NAME} {VERSION}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_contains_name_and_version() {
        let banner = product_banner();
        assert!(banner.starts_with(PRODUCT_NAME));
        assert!(banner.ends_with(VERSION));
    }
}
