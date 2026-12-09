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
//! saved stream (tests, demos, and the "fake agent" of step D).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::Value;

use crate::agent_team::ClaudeCommand;
use crate::change_store::{ChangeStore, DiffHunk};
use crate::git::GitCli;
use crate::model::{CommitId, RepoPath};

/// The lead agent's id in [`Run::agents`]; sub-agents use the id of the call that started them.
pub const LEAD: &str = "lead";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    Running,
    Done,
    Failed,
    /// Stopped by the lead, the user or the system.
    Stopped,
}

impl AgentStatus {
    pub fn label(self) -> &'static str {
        match self {
            AgentStatus::Running => "running",
            AgentStatus::Done => "done",
            AgentStatus::Failed => "failed",
            AgentStatus::Stopped => "stopped",
        }
    }
}

/// One agent in a run.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentState {
    /// [`LEAD`], or the id of the tool call that started it.
    pub id: String,
    /// The agent that started it; `None` for the lead.
    pub parent: Option<usize>,
    /// The sub-agent type (`coder`), or `lead`.
    pub role: String,
    /// The short task it was given.
    pub task: String,
    /// The model its messages came from, once one arrived.
    pub model: Option<String>,
    pub status: AgentStatus,
    /// What it is doing now, e.g. `Edit src/calc.py`.
    pub activity: Option<String>,
    pub tool_uses: u32,
    /// Tokens used, as Claude Code reports them for sub-agents.
    pub tokens: Option<u64>,
    pub duration_ms: Option<u64>,
    /// Files it changed, relative to the run's directory, in first-touched order.
    pub edited: Vec<String>,
    /// Files it read.
    pub read: Vec<String>,
    /// Tools it was refused.
    pub denied: Vec<String>,
    /// Its final report.
    pub summary: Option<String>,
    /// What it did, oldest first: the newest [`MAX_STEPS`] tool calls, messages and refusals.
    pub steps: Vec<Step>,
    /// Ran in the background (its finish comes as a task notification).
    background: bool,
}

impl AgentState {
    fn new(id: &str, parent: Option<usize>, role: &str, task: &str) -> Self {
        Self {
            id: id.to_owned(),
            parent,
            role: role.to_owned(),
            task: task.to_owned(),
            model: None,
            status: AgentStatus::Running,
            activity: None,
            tool_uses: 0,
            tokens: None,
            duration_ms: None,
            edited: Vec::new(),
            read: Vec::new(),
            denied: Vec::new(),
            steps: Vec::new(),
            summary: None,
            background: false,
        }
    }

    /// How deep in the tree: 0 for the lead.
    pub fn depth(&self, run: &Run) -> usize {
        let mut depth = 0;
        let mut at = self.parent;
        while let Some(i) = at {
            depth += 1;
            at = run.agents.get(i).and_then(|a| a.parent);
        }
        depth
    }
}

/// The line Concede writes first in a saved run, so a replay or the app knows the task.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunHeader {
    /// Always `"concede"`: Claude Code's events never use it.
    #[serde(rename = "type")]
    pub kind: String,
    pub task: String,
    /// The team's one-line summary.
    pub team: String,
    /// The run's branch, when it has its own worktree.
    pub branch: Option<String>,
    /// The commit the run started from, so its changes can be shown after it is merged.
    /// Missing in runs saved before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

impl RunHeader {
    pub const TYPE: &'static str = "concede";

    pub fn new(task: &str, team: &str, branch: Option<&str>) -> Self {
        Self {
            kind: Self::TYPE.to_owned(),
            task: task.to_owned(),
            team: team.to_owned(),
            branch: branch.map(str::to_owned),
            base: None,
        }
    }

    /// The header as one stream line.
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// The stream line Concede appends after it commits a finished run's work. It shares the
/// `"concede"` type with the header (Claude Code never uses it) and carries the commit id.
/// Writing it grows the stream, so a live viewer re-reads and sees the work committed.
pub fn committed_line(commit: &str) -> String {
    serde_json::json!({ "type": RunHeader::TYPE, "committed": commit }).to_string()
}

/// A moment worth showing, in the order it happened. Agents are indices into [`Run::agents`].
#[derive(Debug, Clone, PartialEq)]
pub enum RunEvent {
    /// The session started (first `init`).
    Started { model: Option<String> },
    /// A sub-agent was started.
    AgentStarted { agent: usize },
    /// An agent called a tool; `activity` is the short description.
    Tool { agent: usize, activity: String },
    /// An agent wrote text.
    Said { agent: usize, text: String },
    /// A tool call was refused; `what` is the call's activity, e.g. `$ make deploy`.
    Denied {
        agent: usize,
        tool: String,
        what: String,
    },
    /// A sub-agent finished.
    AgentFinished { agent: usize },
    /// The lead finished a turn. A run with background sub-agents has several.
    Result { text: String, is_error: bool },
}

/// How many steps an agent keeps; older ones are dropped (the run file has them all).
pub const MAX_STEPS: usize = 200;

/// One thing an agent did, for its history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    /// The tool call's activity (`Edit src/a.py`), the message, or the refused call.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Tool,
    Said,
    Denied,
}

/// Cost per model, from the last result.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelCost {
    pub model: String,
    pub cost_usd: f64,
}

/// The state of a run, built from its event stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The run's directory, from `init`; file paths are made relative to it.
    pub cwd: Option<String>,
    /// What Concede recorded when it started the run (the saved stream's first line).
    pub header: Option<RunHeader>,
    pub session_id: Option<String>,
    /// The commit Concede made on the run's branch once it finished, when it did. Written to
    /// the stream *after* the agents stop (Concede's own line), so a live viewer re-reads and
    /// sees the work as committed rather than uncommitted.
    pub committed: Option<String>,
    /// Index 0 is the lead.
    pub agents: Vec<AgentState>,
    /// The lead's last result text.
    pub result: Option<String>,
    pub is_error: bool,
    pub cost_usd: Option<f64>,
    pub model_costs: Vec<ModelCost>,
    /// Lines that weren't JSON (Claude Code prints none; kept to show if it does).
    pub stray_lines: usize,
    /// The most sub-agents that ran at the same time.
    pub peak_running: usize,
    /// The last event was the lead's result (with nothing running, the run is over).
    last_was_result: bool,
    /// Which agent made each tool call, by call id.
    tool_owner: HashMap<String, usize>,
    /// What each tool call was, by call id, to explain a refusal.
    tool_activity: HashMap<String, String>,
    peak_by_role: HashMap<String, usize>,
    started: bool,
}

impl Default for Run {
    fn default() -> Self {
        Self::new()
    }
}

impl Run {
    pub fn new() -> Self {
        Self {
            cwd: None,
            header: None,
            session_id: None,
            committed: None,
            agents: vec![AgentState::new(LEAD, None, LEAD, "")],
            result: None,
            is_error: false,
            cost_usd: None,
            model_costs: Vec::new(),
            stray_lines: 0,
            peak_running: 0,
            last_was_result: false,
            tool_owner: HashMap::new(),
            tool_activity: HashMap::new(),
            peak_by_role: HashMap::new(),
            started: false,
        }
    }

    /// A run from a whole saved stream.
    pub fn from_stream(text: &str) -> Self {
        let mut run = Self::new();
        for line in text.lines() {
            run.apply_line(line);
        }
        run
    }

    pub fn lead(&self) -> &AgentState {
        &self.agents[0]
    }

    /// Sub-agents, in the order they started.
    pub fn sub_agents(&self) -> &[AgentState] {
        &self.agents[1..]
    }

    /// Sub-agents still running.
    pub fn running(&self) -> usize {
        self.sub_agents()
            .iter()
            .filter(|a| a.status == AgentStatus::Running)
            .count()
    }

    /// The lead gave its final answer and no sub-agent is running.
    pub fn finished(&self) -> bool {
        self.last_was_result && self.running() == 0
    }

    /// Every file any agent changed, in first-touched order.
    pub fn files_edited(&self) -> Vec<String> {
        let mut files: Vec<String> = Vec::new();
        for agent in &self.agents {
            for f in &agent.edited {
                if !files.contains(f) {
                    files.push(f.clone());
                }
            }
        }
        files
    }

    fn agent_by_id(&self, id: &str) -> Option<usize> {
        self.agents.iter().position(|a| a.id == id)
    }

    /// The agent a message belongs to: its `parent_tool_use_id`, or the lead.
    fn owner(&mut self, event: &Value) -> usize {
        match event.get("parent_tool_use_id").and_then(Value::as_str) {
            Some(id) => match self.agent_by_id(id) {
                Some(i) => i,
                // A message from a sub-agent we didn't see start: add it.
                None => self.add_agent(id, Some(0), "agent", ""),
            },
            None => 0,
        }
    }

    fn add_agent(&mut self, id: &str, parent: Option<usize>, role: &str, task: &str) -> usize {
        self.agents.push(AgentState::new(id, parent, role, task));
        self.peak_running = self.peak_running.max(self.running());
        let same_role = self
            .sub_agents()
            .iter()
            .filter(|a| a.role == role && a.status == AgentStatus::Running)
            .count();
        let peak = self.peak_by_role.entry(role.to_owned()).or_default();
        *peak = (*peak).max(same_role);
        self.agents.len() - 1
    }

    /// The most sub-agents of `role` that ran at the same time.
    pub fn peak_of(&self, role: &str) -> usize {
        self.peak_by_role.get(role).copied().unwrap_or(0)
    }

    fn relative(&self, path: &str) -> String {
        match &self.cwd {
            Some(cwd) => relative_to(cwd, path),
            None => path.to_owned(),
        }
    }

    /// Fold one stream line into the run and return what is worth showing.
    pub fn apply_line(&mut self, line: &str) -> Vec<RunEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            self.stray_lines += 1;
            return Vec::new();
        };
        let mut out = Vec::new();
        let kind = event.get("type").and_then(Value::as_str);
        if matches!(kind, Some("assistant" | "user" | "result")) {
            self.last_was_result = kind == Some("result");
        }
        match kind {
            Some("system") => self.system(&event, &mut out),
            Some("assistant") => self.assistant(&event, &mut out),
            Some("user") => self.user(&event, &mut out),
            Some("result") => self.result(&event, &mut out),
            Some(RunHeader::TYPE) => {
                // Two kinds of Concede line share the type: the header (first line) and the
                // committed marker (last). Tell them apart by shape so one never clobbers the
                // other, and never null out a header already read.
                if let Some(commit) = event.get("committed").and_then(Value::as_str) {
                    self.committed = Some(commit.to_owned());
                } else if let Ok(header) = serde_json::from_value::<RunHeader>(event.clone()) {
                    self.header = Some(header);
                }
            }
            _ => {}
        }
        self.record_steps(&out);
        out
    }

    fn record_steps(&mut self, events: &[RunEvent]) {
        for event in events {
            let (agent, kind, text) = match event {
                RunEvent::Tool { agent, activity } => (*agent, StepKind::Tool, activity),
                RunEvent::Said { agent, text } => (*agent, StepKind::Said, text),
                RunEvent::Denied { agent, what, .. } => (*agent, StepKind::Denied, what),
                _ => continue,
            };
            let Some(a) = self.agents.get_mut(agent) else {
                continue;
            };
            // A refusal follows the call it refuses: replace that step rather than repeat it.
            if kind == StepKind::Denied
                && a.steps
                    .last()
                    .is_some_and(|s| s.kind == StepKind::Tool && &s.text == text)
            {
                a.steps.pop();
            }
            a.steps.push(Step {
                kind,
                text: text.clone(),
            });
            if a.steps.len() > MAX_STEPS {
                a.steps.remove(0);
            }
        }
    }

    fn system(&mut self, event: &Value, out: &mut Vec<RunEvent>) {
        let s = |key: &str| event.get(key).and_then(Value::as_str);
        match s("subtype") {
            Some("init") => {
                if let Some(cwd) = s("cwd") {
                    self.cwd = Some(cwd.to_owned());
                }
                if let Some(id) = s("session_id") {
                    self.session_id = Some(id.to_owned());
                }
                if !self.started {
                    self.started = true;
                    let model = s("model").map(str::to_owned);
                    self.agents[0].model = model.clone();
                    out.push(RunEvent::Started { model });
                }
            }
            Some("task_started") => {
                let Some(id) = s("tool_use_id") else { return };
                let i = match self.agent_by_id(id) {
                    Some(i) => i,
                    None => {
                        let role = s("subagent_type").unwrap_or("agent");
                        let task = s("description").unwrap_or("");
                        let i = self.add_agent(id, Some(0), role, task);
                        out.push(RunEvent::AgentStarted { agent: i });
                        i
                    }
                };
                self.agents[i].background = event
                    .get("is_backgrounded")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
            }
            Some("task_progress") => {
                if let Some(i) = s("tool_use_id").and_then(|id| self.agent_by_id(id)) {
                    self.usage(i, event);
                }
            }
            Some("task_notification") => {
                let Some(i) = s("tool_use_id").and_then(|id| self.agent_by_id(id)) else {
                    return;
                };
                self.usage(i, event);
                if let Some(summary) = s("summary") {
                    self.agents[i].summary = Some(summary.to_owned());
                }
                let status = match s("status") {
                    Some("completed") => AgentStatus::Done,
                    Some("failed") => AgentStatus::Failed,
                    Some(_) => AgentStatus::Stopped,
                    None => AgentStatus::Done,
                };
                self.finish(i, status, out);
            }
            Some("permission_denied") => {
                let tool = s("tool_name").unwrap_or("a tool").to_owned();
                let id = s("tool_use_id").unwrap_or("");
                let agent = self.tool_owner.get(id).copied().unwrap_or(0);
                let what = self
                    .tool_activity
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| tool.clone());
                self.agents[agent].denied.push(what.clone());
                out.push(RunEvent::Denied { agent, tool, what });
            }
            _ => {}
        }
    }

    fn usage(&mut self, i: usize, event: &Value) {
        let Some(usage) = event.get("usage") else {
            return;
        };
        let agent = &mut self.agents[i];
        if let Some(t) = usage.get("total_tokens").and_then(Value::as_u64) {
            agent.tokens = Some(t);
        }
        if let Some(d) = usage.get("duration_ms").and_then(Value::as_u64) {
            agent.duration_ms = Some(d);
        }
    }

    fn finish(&mut self, i: usize, status: AgentStatus, out: &mut Vec<RunEvent>) {
        if self.agents[i].status == AgentStatus::Running {
            self.agents[i].status = status;
            self.agents[i].activity = None;
            out.push(RunEvent::AgentFinished { agent: i });
        }
    }

    fn assistant(&mut self, event: &Value, out: &mut Vec<RunEvent>) {
        let agent = self.owner(event);
        let Some(message) = event.get("message") else {
            return;
        };
        // Claude Code marks its own messages (errors, notices) with a `<synthetic>` model.
        if let Some(model) = message.get("model").and_then(Value::as_str)
            && !model.starts_with('<')
        {
            self.agents[agent].model = Some(model.to_owned());
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            return;
        };
        for block in content {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                    if !text.trim().is_empty() {
                        out.push(RunEvent::Said {
                            agent,
                            text: text.trim().to_owned(),
                        });
                    }
                }
                Some("tool_use") => self.tool_use(agent, block, out),
                _ => {}
            }
        }
    }

    fn tool_use(&mut self, agent: usize, block: &Value, out: &mut Vec<RunEvent>) {
        let id = block.get("id").and_then(Value::as_str).unwrap_or("");
        // The same message can arrive in several events; count each call once.
        if !id.is_empty() && self.tool_owner.contains_key(id) {
            return;
        }
        self.tool_owner.insert(id.to_owned(), agent);
        let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
        let input = block.get("input").cloned().unwrap_or(Value::Null);
        let field = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("");
        let path = |s: &Self| {
            let p = [field("file_path"), field("notebook_path"), field("path")]
                .into_iter()
                .find(|p| !p.is_empty())
                .unwrap_or("");
            s.relative(p)
        };
        let activity = match name {
            "Agent" | "Task" => {
                let role = match field("subagent_type") {
                    "" => "general-purpose",
                    r => r,
                };
                let child = self.add_agent(id, Some(agent), role, field("description"));
                out.push(RunEvent::AgentStarted { agent: child });
                format!("→ {role}: {}", field("description"))
            }
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                let file = path(self);
                let edited = &mut self.agents[agent].edited;
                if !file.is_empty() && !edited.contains(&file) {
                    edited.push(file.clone());
                }
                format!("{name} {file}")
            }
            "Read" => {
                let file = path(self);
                let read = &mut self.agents[agent].read;
                if !file.is_empty() && !read.contains(&file) {
                    read.push(file.clone());
                }
                format!("Read {file}")
            }
            "Bash" => format!("$ {}", first_line(field("command"))),
            "Grep" | "Glob" => format!("{name} {}", field("pattern")),
            "TodoWrite" => "updated its plan".to_owned(),
            "WebSearch" => format!("search: {}", field("query")),
            "WebFetch" => format!("fetch {}", field("url")),
            other => other.to_owned(),
        };
        self.tool_activity.insert(id.to_owned(), activity.clone());
        let a = &mut self.agents[agent];
        a.tool_uses += 1;
        a.activity = Some(activity.clone());
        out.push(RunEvent::Tool { agent, activity });
    }

    fn user(&mut self, event: &Value, out: &mut Vec<RunEvent>) {
        // A foreground sub-agent ends when its call's result comes back to its parent.
        let Some(content) = event
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };
        for block in content {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            if let Some(i) = self.agent_by_id(id)
                && !self.agents[i].background
            {
                let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                if self.agents[i].summary.is_none() {
                    self.agents[i].summary = tool_result_text(block);
                }
                let status = if failed {
                    AgentStatus::Failed
                } else {
                    AgentStatus::Done
                };
                self.finish(i, status, out);
            }
        }
    }

    fn result(&mut self, event: &Value, out: &mut Vec<RunEvent>) {
        let text = event
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let is_error = event.get("is_error").and_then(Value::as_bool) == Some(true)
            || event
                .get("subtype")
                .and_then(Value::as_str)
                .is_some_and(|s| s != "success");
        self.result = Some(text.clone());
        self.is_error = is_error;
        if let Some(cost) = event.get("total_cost_usd").and_then(Value::as_f64) {
            self.cost_usd = Some(cost);
        }
        if let Some(models) = event.get("modelUsage").and_then(Value::as_object) {
            self.model_costs = models
                .iter()
                .map(|(model, usage)| ModelCost {
                    model: model.clone(),
                    cost_usd: usage.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0),
                })
                .collect();
        }
        self.agents[0].activity = None;
        out.push(RunEvent::Result { text, is_error });
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    let mut short: String = line.chars().take(100).collect();
    if short.len() < line.len() || text.lines().nth(1).is_some() {
        short.push('…');
    }
    short
}

fn tool_result_text(block: &Value) -> Option<String> {
    match block.get("content")? {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let text: Vec<&str> = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect();
            (!text.is_empty()).then(|| text.join("\n"))
        }
        _ => None,
    }
}

/// A run's id: a timestamp (`YYYYMMDD-HHMMSS`) and up to five words of the task, so runs
/// sort by time and read at a glance.
/// The task words of a run id (`20261205-144832-add-a-remove` → `add-a-remove`): the run's
/// intent in the decision log.
pub fn run_slug(id: &str) -> &str {
    id.splitn(3, '-').nth(2).unwrap_or(id)
}

pub fn run_id(task: &str, timestamp: &str) -> String {
    let words: Vec<String> = task
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(str::to_ascii_lowercase)
        .collect();
    let slug = if words.is_empty() {
        "run".to_owned()
    } else {
        words.join("-")
    };
    format!("{timestamp}-{slug}")
}

/// Where a run keeps things, all under the repo's `.concede/` and ignored by git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPaths {
    /// The saved event stream.
    pub stream: PathBuf,
    /// The run's own working tree.
    pub worktree: PathBuf,
    /// Its branch.
    pub branch: String,
}

impl RunPaths {
    pub fn new(root: &Path, id: &str) -> Self {
        let data = root.join(crate::store::DATA_DIR);
        Self {
            stream: data.join("runs").join(format!("{id}.jsonl")),
            worktree: data.join("worktrees").join(id),
            branch: format!("concede/{id}"),
        }
    }

    /// Create the parent folders, each with a `.gitignore` of `*`, so runs and worktrees
    /// never show up as changes.
    pub fn prepare(&self) -> std::io::Result<()> {
        for path in [&self.stream, &self.worktree] {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
                let ignore = dir.join(".gitignore");
                if !ignore.exists() {
                    std::fs::write(ignore, "*\n")?;
                }
            }
        }
        Ok(())
    }
}

/// Where a run's files are: its worktree while it exists, else its branch.
struct RunPlace {
    branch: Option<String>,
    branch_tip: Option<CommitId>,
    /// The commit it started from.
    base: Option<CommitId>,
    workdir: Option<PathBuf>,
}

impl RunPlace {
    fn find(repo: &GitCli, run: &Run) -> crate::Result<Self> {
        let header = run.header.as_ref();
        let branch = header.and_then(|h| h.branch.clone());
        let recorded_base = header
            .and_then(|h| h.base.as_deref())
            .and_then(|b| CommitId::new(b).ok());
        let branch_tip = match &branch {
            Some(b) => repo.resolve(b)?,
            None => None,
        };
        // Runs saved before the base was recorded: where the branch split off the checkout.
        let base = match (recorded_base, &branch_tip) {
            (Some(base), _) => Some(base),
            (None, Some(tip)) => match repo.head()? {
                Some(head) => repo.merge_base(tip, &head)?,
                None => None,
            },
            (None, None) => repo.head()?,
        };
        let workdir = run.cwd.as_deref().map(PathBuf::from).filter(|d| d.is_dir());
        Ok(Self {
            branch,
            branch_tip,
            base,
            workdir,
        })
    }
}

/// The commit a run started from: recorded in its header, or for older runs where its
/// branch split off the checkout at `root`. Blocking: runs git.
pub fn run_base(root: &Path, run: &Run) -> Option<CommitId> {
    let repo = GitCli::open(root).ok()?;
    RunPlace::find(&repo, run).ok()?.base
}

/// Lines added and removed per file the run's agents changed, versus where the run
/// started; files without changes left out. Cheap while the worktree exists (two git
/// processes however many files), one process per file after. Blocking: runs git.
pub fn run_line_counts(root: &Path, run: &Run) -> crate::Result<Vec<(String, u32, u32)>> {
    let repo = GitCli::open(root)?;
    let place = RunPlace::find(&repo, run)?;
    let edited = run.files_edited();
    let count = |hunks: &[DiffHunk]| {
        hunks.iter().fold((0, 0), |(a, r), h| {
            (a + h.hunk.new_lines, r + h.hunk.old_lines)
        })
    };
    let mut out = Vec::new();
    if let Some(dir) = &place.workdir {
        let changes = GitCli::open(dir)?.working_tree_changes(place.base.as_ref())?;
        for (path, hunks) in changes {
            if edited.iter().any(|f| f == path.as_str()) {
                let (a, r) = count(&hunks);
                out.push((path.as_str().to_owned(), a, r));
            }
        }
    } else if let (Some(tip), Some(base)) = (&place.branch_tip, &place.base) {
        for file in &edited {
            let Ok(path) = RepoPath::new(file.clone()) else {
                continue;
            };
            let hunks = repo.diff_commits(base, tip, &path)?;
            if !hunks.is_empty() {
                let (a, r) = count(&hunks);
                out.push((file.clone(), a, r));
            }
        }
    }
    Ok(out)
}

/// A file as an agent run left it, with the run's changes to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFile {
    pub text: String,
    /// Versus the commit the run started from.
    pub hunks: Vec<DiffHunk>,
    /// Where the text came from, for a label: the worktree while it exists (live edits
    /// included), else the run's branch.
    pub from: RunFileSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunFileSource {
    Worktree,
    Branch(String),
}

/// Read `path` (relative to the run's directory) as the run left it. Prefers the run's
/// worktree, which also shows a live run's uncommitted edits; once that is removed, reads
/// the run's branch. Errors are messages for the reader. Blocking: runs git.
pub fn run_file(root: &Path, run: &Run, path: &RepoPath) -> Result<RunFile, String> {
    let fail = |e: crate::Error| format!("Couldn't read the run's {path}: {e}");
    let repo = GitCli::open(root).map_err(fail)?;
    let RunPlace {
        branch,
        branch_tip,
        base,
        workdir,
    } = RunPlace::find(&repo, run).map_err(fail)?;
    if let Some(dir) = workdir {
        let full = dir.join(path.as_str());
        let text = match std::fs::read(&full) {
            Ok(bytes) => {
                String::from_utf8(bytes).map_err(|_| format!("{path} isn't a text file."))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("The run deleted {path}."));
            }
            Err(e) => return Err(format!("Couldn't read {path}: {e}")),
        };
        let store = GitCli::open(dir).map_err(fail)?;
        let hunks = store.file_diff(base.as_ref(), path).map_err(fail)?;
        return Ok(RunFile {
            text,
            hunks,
            from: RunFileSource::Worktree,
        });
    }
    let (Some(branch), Some(tip)) = (branch.as_deref(), branch_tip) else {
        return Err(match branch {
            Some(b) => format!(
                "The run's worktree and its branch {b} are gone (merged or dropped), so its \
                 version of {path} can't be shown."
            ),
            None => {
                format!("The run's directory is gone, so its version of {path} can't be shown.")
            }
        });
    };
    let Some(blob) = repo.blob_at(&tip, path).map_err(fail)? else {
        return Err(format!("The run deleted {path}."));
    };
    let text = repo.blob_text(&blob).map_err(fail)?;
    let hunks = match &base {
        Some(base) => repo.diff_commits(base, &tip, path).map_err(fail)?,
        None => Vec::new(),
    };
    Ok(RunFile {
        text,
        hunks,
        from: RunFileSource::Branch(branch.to_owned()),
    })
}

/// The run saved most recently under `root`'s `.concede/runs/`, if any.
pub fn latest_run(root: &Path) -> Option<PathBuf> {
    let dir = root.join(crate::store::DATA_DIR).join("runs");
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()
        .map(|(_, path)| path)
}

/// `path` relative to `cwd` with `/` separators, or `path` unchanged when it isn't inside.
/// Claude Code reports Windows paths with `\` and a drive letter (`C:\dev\app\a.cs`), so
/// both separators count, and a Windows path compares without regard to case.
fn relative_to(cwd: &str, path: &str) -> String {
    let split = |p: &str| -> Vec<String> {
        p.split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (base, full) = (split(cwd), split(path));
    let windows = cwd.as_bytes().get(1) == Some(&b':');
    let same = |a: &String, b: &String| {
        if windows {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    if full.len() > base.len() && base.iter().zip(&full).all(|(a, b)| same(a, b)) {
        full[base.len()..].join("/")
    } else {
        path.to_owned()
    }
}

/// Follows a saved run as it grows: each [`poll`](Self::poll) reads only what was added.
#[derive(Debug, Clone)]
pub struct RunTail {
    pub path: PathBuf,
    pub run: Run,
    /// Bytes read so far.
    offset: u64,
    /// The start of a line whose end hasn't been written yet, as bytes: a poll can land in
    /// the middle of a multi-byte character.
    partial: Vec<u8>,
    /// When the file last grew.
    pub last_growth: Option<std::time::SystemTime>,
}

impl RunTail {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_owned(),
            run: Run::new(),
            offset: 0,
            partial: Vec::new(),
            last_growth: None,
        }
    }

    /// Read what was added since the last poll. True when the run changed.
    pub fn poll(&mut self) -> std::io::Result<bool> {
        use std::io::{Seek, SeekFrom};
        let mut file = std::fs::File::open(&self.path)?;
        let meta = file.metadata()?;
        let len = meta.len();
        if len < self.offset {
            // Rewritten from the start: read it again.
            *self = Self::new(&self.path);
        }
        if len == self.offset {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut added = Vec::new();
        // `by_ref` lends the file to `take` instead of giving it away.
        file.by_ref()
            .take(len - self.offset)
            .read_to_end(&mut added)?;
        self.offset = len;
        self.last_growth = meta.modified().ok();
        self.partial.extend_from_slice(&added);
        // Only whole lines are decoded; a `\n` byte never occurs inside a UTF-8 character.
        if let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') {
            let rest = self.partial.split_off(end + 1);
            let complete = std::mem::replace(&mut self.partial, rest);
            for line in String::from_utf8_lossy(&complete).lines() {
                self.run.apply_line(line);
            }
        }
        Ok(true)
    }
}

/// Why a refused shell command might have been refused, for a hint: Claude Code checks every
/// part of a chained command (`a; b`, `a && b`, `a | b`) against the rules on its own.
/// Whether an untracked file is part of Concede's decision log (decisions, captures,
/// reviews), which a run commits with the code even though no agent wrote it with a file
/// tool: the MCP server and the capture hook write these.
pub fn is_decision_log_file(path: &RepoPath) -> bool {
    path.as_str().strip_prefix(".concede/").is_some_and(|rest| {
        rest.ends_with(".json") && !rest.starts_with("runs/") && !rest.starts_with("worktrees/")
    })
}

pub fn denial_hint(what: &str) -> Option<&'static str> {
    let command = what.strip_prefix("$ ")?;
    let chained = [";", "&&", "||", "|", "$(", "`"]
        .iter()
        .any(|op| command.contains(op));
    chained.then_some("each part of a chained command must be allowed on its own")
}

/// The `CLAUDE.md` files Claude Code would load twice for a run in `workdir`, a worktree
/// inside the repo at `root`: Claude Code also reads memory files in parent folders, and the
/// repo's own tracked ones are already in the worktree. `CLAUDE.local.md` is kept: it isn't
/// tracked, so the worktree doesn't have it. Empty when the run is in the repo itself.
pub fn duplicate_memory(root: &Path, workdir: &Path) -> Vec<PathBuf> {
    if workdir == root || !workdir.starts_with(root) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for dir in workdir.ancestors().skip(1) {
        if !dir.starts_with(root) {
            break;
        }
        for file in [dir.join("CLAUDE.md"), dir.join(".claude").join("CLAUDE.md")] {
            if file.is_file() {
                found.push(file);
            }
        }
    }
    found
}

/// How a run's process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunExit {
    pub success: bool,
    pub code: Option<i32>,
    /// What it printed to stderr, for when it failed.
    pub stderr: String,
}

/// A started run: its stream, line by line, then how it ended.
pub trait AgentProcess: Send {
    /// The next stream line; `None` when the stream ended.
    fn next_line(&mut self) -> Option<std::io::Result<String>>;
    /// Wait for the process to end.
    fn finish(&mut self) -> std::io::Result<RunExit>;
}

/// Starts runs. Tests and demos replay saved streams instead of starting `claude`.
pub trait AgentRunner {
    fn start(&self, command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>>;
}

/// Starts the real `claude`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeRunner;

impl AgentRunner for ClaudeRunner {
    fn start(&self, command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>> {
        let mut child = Command::new(program_path(&command.program))
            .args(&command.args)
            .current_dir(&command.cwd)
            // The task is an argument; an open stdin makes claude wait for more.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    std::io::Error::new(
                        e.kind(),
                        format!(
                            "`{}` was not found: install Claude Code and sign in \
                             (see docs/capture.md)",
                            command.program
                        ),
                    )
                } else {
                    e
                }
            })?;
        let stdout = child.stdout.take().map(BufReader::new);
        // Read stderr on its own thread, so a chatty stderr can't fill its pipe and stall
        // the process while we are reading stdout.
        let stderr = child.stderr.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = pipe.read_to_string(&mut text);
                text
            })
        });
        Ok(Box::new(ClaudeProcess {
            child,
            stdout,
            stderr,
        }))
    }
}

/// On Windows, Rust looks only for `<program>.exe` on PATH, but an npm install of Claude Code
/// puts a `claude.cmd` there. Find either; elsewhere (or with a path given) use it as is.
fn program_path(program: &str) -> PathBuf {
    if !cfg!(windows) || program.contains(['/', '\\']) {
        return PathBuf::from(program);
    }
    let Some(path) = std::env::var_os("PATH") else {
        return PathBuf::from(program);
    };
    find_program(
        program,
        std::env::split_paths(&path),
        &["exe", "cmd", "bat"],
    )
    .unwrap_or_else(|| PathBuf::from(program))
}

/// The first `<dir>/<program>.<ext>` that is a file, trying every extension in each folder.
fn find_program(
    program: &str,
    dirs: impl IntoIterator<Item = PathBuf>,
    extensions: &[&str],
) -> Option<PathBuf> {
    dirs.into_iter().find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(format!("{program}.{ext}")))
            .find(|candidate| candidate.is_file())
    })
}

struct ClaudeProcess {
    child: Child,
    stdout: Option<BufReader<ChildStdout>>,
    stderr: Option<JoinHandle<String>>,
}

impl AgentProcess for ClaudeProcess {
    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        let reader = self.stdout.as_mut()?;
        // Bytes, then a lossy conversion: one bad byte in a tool's output must not end the
        // run the way `read_line`'s "invalid UTF-8" error would.
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => None,
            Ok(_) => Some(Ok(String::from_utf8_lossy(&line).into_owned())),
            Err(e) => Some(Err(e)),
        }
    }

    fn finish(&mut self) -> std::io::Result<RunExit> {
        self.stdout = None;
        let status = self.child.wait()?;
        let stderr = self
            .stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        Ok(RunExit {
            success: status.success(),
            code: status.code(),
            stderr,
        })
    }
}

/// Dropped without [`AgentProcess::finish`] (reading its output failed, or the caller gave
/// up): stop the agent rather than leave it editing files with nobody watching.
impl Drop for ClaudeProcess {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Replays a saved stream instead of starting anything, optionally paced like a live run.
#[derive(Debug, Clone)]
pub struct ReplayRunner {
    pub path: PathBuf,
    /// Pause between lines.
    pub delay: Duration,
}

impl ReplayRunner {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_owned(),
            delay: Duration::ZERO,
        }
    }
}

impl AgentRunner for ReplayRunner {
    fn start(&self, _command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>> {
        let text = std::fs::read_to_string(&self.path)?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        Ok(Box::new(Replay {
            lines: lines.into_iter(),
            delay: self.delay,
        }))
    }
}

struct Replay {
    lines: std::vec::IntoIter<String>,
    delay: Duration,
}

impl AgentProcess for Replay {
    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        let line = self.lines.next()?;
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        Some(Ok(line))
    }

    fn finish(&mut self) -> std::io::Result<RunExit> {
        Ok(RunExit {
            success: true,
            code: Some(0),
            stderr: String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_runs_file_comes_from_its_worktree_then_its_branch() {
        use crate::git::tests::TestRepo;
        let repo = TestRepo::new();
        repo.write("a.txt", "one\ntwo\n");
        let base = repo.commit_all("base");
        let wt = repo.path().join(".concede/worktrees/r1");
        repo.store()
            .add_worktree(&wt, "concede/r1")
            .expect("worktree");
        std::fs::write(wt.join("a.txt"), "one\n2\n").expect("edit");
        let mut header = RunHeader::new("t", "pair", Some("concede/r1"));
        header.base = Some(base.to_string());
        let init = serde_json::json!({"type": "system", "subtype": "init", "cwd": wt});
        let run = Run::from_stream(&format!("{}\n{init}\n", header.to_line()));
        let a = RepoPath::new("a.txt").expect("path");

        let live = run_file(repo.path(), &run, &a).expect("from the worktree");
        assert_eq!(live.from, RunFileSource::Worktree);
        assert_eq!(live.text, "one\n2\n");
        assert_eq!(
            live.hunks.len(),
            1,
            "uncommitted edits show while the run is live"
        );
        assert_eq!(live.hunks[0].removed, ["two"]);
        let edit = serde_json::json!({"type": "assistant", "message": {"id": "m1",
            "model": "claude-haiku-5-5", "content": [{"type": "tool_use", "id": "t1",
            "name": "Edit", "input": {"file_path": wt.join("a.txt")}}]}});
        let edited_run = Run::from_stream(&format!("{}\n{init}\n{edit}\n", header.to_line()));
        assert_eq!(edited_run.files_edited(), ["a.txt"]);
        assert_eq!(
            run_line_counts(repo.path(), &edited_run).expect("counts"),
            [("a.txt".to_owned(), 1, 1)]
        );

        // Finished: committed on its branch, worktree removed (branch kept).
        let wt_repo = GitCli::open(&wt).expect("open");
        wt_repo.commit_changes("run", &[]).expect("commit");
        repo.git(&["worktree", "remove", "--force", wt.to_str().expect("utf-8")]);
        let done = run_file(repo.path(), &run, &a).expect("from the branch");
        assert_eq!(done.from, RunFileSource::Branch("concede/r1".into()));
        assert_eq!(done.text, "one\n2\n");
        assert_eq!(done.hunks[0].removed, ["two"]);
        assert_eq!(
            run_line_counts(repo.path(), &edited_run).expect("counts"),
            [("a.txt".to_owned(), 1, 1)],
            "the same counts from the branch"
        );

        repo.git(&["branch", "-D", "concede/r1"]);
        let gone = run_file(repo.path(), &run, &a).expect_err("nothing left");
        assert!(gone.contains("gone"), "{gone}");
    }

    #[test]
    fn decision_log_files_are_recognised() {
        let is = |p: &str| super::is_decision_log_file(&RepoPath::new(p).expect("path"));
        assert!(is(".concede/decisions/01M93X7BBYZXFES9WRRJ0AJQNJ.json"));
        assert!(is(".concede/captures/01M93X75NARHF64VNEXZJV6GMW.json"));
        assert!(!is(".concede/runs/x.jsonl"));
        assert!(!is(".concede/capture-errors.log"));
        assert!(!is("src/.concede/decisions/a.json"));
        assert!(!is("bin/Debug/app.json"));
    }

    use super::*;

    const PROBE: &str = include_str!("../tests/fixtures/claude-code/team-run.jsonl");

    fn by_role<'a>(run: &'a Run, role: &str) -> &'a AgentState {
        run.agents
            .iter()
            .find(|a| a.role == role)
            .unwrap_or_else(|| panic!("no {role}"))
    }

    #[test]
    fn the_probe_run_has_a_lead_and_two_sub_agents() {
        let run = Run::from_stream(PROBE);
        assert_eq!(run.cwd.as_deref(), Some("/work/acme"));
        assert_eq!(run.agents.len(), 3);
        assert_eq!(run.lead().model.as_deref(), Some("claude-haiku-5-5"));
        let coder = by_role(&run, "coder");
        let tester = by_role(&run, "tester");
        assert_eq!(coder.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(tester.model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(coder.parent, Some(0));
        assert_eq!(coder.depth(&run), 1);
        assert_eq!(coder.task, "Add is_even to calc.py");
    }

    #[test]
    fn files_are_relative_and_split_into_read_and_edited() {
        let run = Run::from_stream(PROBE);
        let coder = by_role(&run, "coder");
        assert_eq!(coder.read, ["calc.py"]);
        assert_eq!(coder.edited, ["calc.py"]);
        assert_eq!(by_role(&run, "tester").edited, ["test_calc.py"]);
        assert_eq!(run.files_edited(), ["calc.py", "test_calc.py"]);
    }

    #[test]
    fn sub_agents_finish_with_usage_and_a_summary() {
        let run = Run::from_stream(PROBE);
        assert_eq!(run.running(), 0);
        let coder = by_role(&run, "coder");
        assert_eq!(coder.status, AgentStatus::Done);
        assert_eq!(coder.tokens, Some(7002));
        assert_eq!(coder.duration_ms, Some(4172));
        assert_eq!(coder.tool_uses, 2);
        assert!(
            coder
                .summary
                .as_deref()
                .is_some_and(|s| s.contains("is_even"))
        );
        assert_eq!(coder.activity, None, "a finished agent is doing nothing");
    }

    #[test]
    fn a_denied_tool_is_charged_to_the_agent_that_asked() {
        let run = Run::from_stream(PROBE);
        let denied = &by_role(&run, "tester").denied;
        assert_eq!(denied.len(), 1);
        assert!(denied[0].starts_with("$ python3 -m unittest"), "{denied:?}");
        assert!(run.lead().denied.is_empty());
    }

    #[test]
    fn each_agent_keeps_its_steps_in_order() {
        let run = Run::from_stream(PROBE);
        let coder = by_role(&run, "coder");
        let tools: Vec<&str> = coder
            .steps
            .iter()
            .filter(|s| s.kind == StepKind::Tool)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(tools.first(), Some(&"Read calc.py"), "{tools:?}");
        assert!(tools.contains(&"Edit calc.py"), "{tools:?}");
        let tester = by_role(&run, "tester");
        let refused: Vec<_> = tester
            .steps
            .iter()
            .filter(|s| s.kind == StepKind::Denied)
            .collect();
        assert_eq!(refused.len(), 1);
        assert!(
            !tester
                .steps
                .iter()
                .any(|s| s.kind == StepKind::Tool && s.text == refused[0].text),
            "a refused call shows once, as refused"
        );
    }

    #[test]
    fn the_last_result_and_cost_per_model_win() {
        let run = Run::from_stream(PROBE);
        assert!(!run.is_error);
        assert!(
            run.result
                .as_deref()
                .is_some_and(|r| r.contains("5 tests pass"))
        );
        let cost = run.cost_usd.expect("cost");
        assert!(cost > 0.02 && cost < 0.04, "{cost}");
        assert_eq!(run.model_costs.len(), 2);
        let sum: f64 = run.model_costs.iter().map(|m| m.cost_usd).sum();
        assert!((sum - cost).abs() < 1e-9);
    }

    #[test]
    fn events_come_in_order_for_a_live_view() {
        let mut run = Run::new();
        let events: Vec<RunEvent> = PROBE.lines().flat_map(|l| run.apply_line(l)).collect();
        assert!(matches!(events[0], RunEvent::Started { .. }));
        let started: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                RunEvent::AgentStarted { agent } => Some(run.agents[*agent].role.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(started, ["coder", "tester"], "each start reported once");
        let finished = events
            .iter()
            .filter(|e| matches!(e, RunEvent::AgentFinished { .. }))
            .count();
        assert_eq!(finished, 2);
        let results = events
            .iter()
            .filter(|e| matches!(e, RunEvent::Result { .. }))
            .count();
        assert_eq!(results, 3, "one per lead turn");
        assert!(events.iter().any(|e| matches!(
            e,
            RunEvent::Tool { activity, .. } if activity == "Edit calc.py"
        )));
    }

    #[test]
    fn peaks_count_sub_agents_running_at_once() {
        let run = Run::from_stream(PROBE);
        assert_eq!(
            run.peak_running, 1,
            "the tester started after the coder finished"
        );
        assert_eq!(run.peak_of("coder"), 1);
        let mut run = Run::new();
        for id in ["a", "b"] {
            run.apply_line(&format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Agent","input":{{"subagent_type":"coder"}}}}]}}}}"#));
        }
        assert_eq!(run.peak_running, 2);
        assert_eq!(run.peak_of("coder"), 2);
        assert_eq!(run.peak_of("tester"), 0);
    }

    #[test]
    fn run_ids_are_sortable_and_readable() {
        let id = run_id("Add is_even() to calc.py, please!", "20261204-231500");
        assert_eq!(id, "20261204-231500-add-is-even-to-calc-py");
        assert_eq!(run_id("   ", "t"), "t-run");
        assert_eq!(run_id("Héllo wörld", "t"), "t-h-llo-w-rld");
        assert_eq!(run_slug(&id), "add-is-even-to-calc-py");
    }

    #[test]
    fn run_paths_live_under_the_data_dir() {
        let paths = RunPaths::new(Path::new("/r"), "20261204-1-x");
        assert_eq!(
            paths.stream,
            Path::new("/r/.concede/runs/20261204-1-x.jsonl")
        );
        assert_eq!(
            paths.worktree,
            Path::new("/r/.concede/worktrees/20261204-1-x")
        );
        assert_eq!(paths.branch, "concede/20261204-1-x");
    }

    #[test]
    fn the_header_line_carries_the_task() {
        let header = RunHeader::new("Add is_even", "pair: coder, reviewer", Some("concede/x"));
        let mut run = Run::new();
        assert!(run.apply_line(&header.to_line()).is_empty());
        assert_eq!(run.header, Some(header));
        assert_eq!(run.agents.len(), 1);
    }

    #[test]
    fn the_committed_marker_records_the_commit_and_keeps_the_header() {
        let header = RunHeader::new("Add is_even", "pair: coder, reviewer", Some("concede/x"));
        let mut run = Run::new();
        run.apply_line(&header.to_line());
        // Concede appends this after the agents stop and it commits their work.
        let events = run.apply_line(&committed_line("abc1234"));
        assert!(events.is_empty(), "the marker isn't an agent step");
        assert_eq!(run.committed.as_deref(), Some("abc1234"));
        // It shares the "concede" type with the header but must not overwrite it.
        assert_eq!(run.header, Some(header));
    }

    #[test]
    fn synthetic_messages_dont_replace_the_model() {
        let mut run = Run::new();
        run.apply_line(
            r#"{"type":"assistant","message":{"model":"claude-haiku-5-5","content":[]}}"#,
        );
        run.apply_line(r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error"}]}}"#);
        assert_eq!(run.lead().model.as_deref(), Some("claude-haiku-5-5"));
    }

    #[test]
    fn repeated_message_events_count_a_tool_call_once() {
        let line = r#"{"type":"assistant","message":{"model":"m","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/x/a.rs"}}]}}"#;
        let mut run = Run::new();
        run.apply_line(line);
        run.apply_line(line);
        assert_eq!(run.lead().tool_uses, 1);
    }

    #[test]
    fn a_foreground_sub_agent_ends_with_its_tool_result() {
        let mut run = Run::new();
        run.apply_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a1","name":"Task","input":{"subagent_type":"coder","description":"do it"}}]}}"#);
        assert_eq!(run.running(), 1);
        let events = run.apply_line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a1","content":[{"type":"text","text":"Done: changed a.rs"}]}]}}"#);
        assert_eq!(events, [RunEvent::AgentFinished { agent: 1 }]);
        assert_eq!(run.agents[1].summary.as_deref(), Some("Done: changed a.rs"));
    }

    #[test]
    fn nested_sub_agents_hang_under_their_parent() {
        let mut run = Run::new();
        run.apply_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a1","name":"Agent","input":{"subagent_type":"coder"}}]}}"#);
        run.apply_line(r#"{"type":"assistant","parent_tool_use_id":"a1","message":{"content":[{"type":"tool_use","id":"a2","name":"Agent","input":{"subagent_type":"Explore"}}]}}"#);
        let explore = by_role(&run, "Explore");
        assert_eq!(explore.parent, Some(1));
        assert_eq!(explore.depth(&run), 2);
    }

    #[test]
    fn junk_and_unknown_events_are_skipped() {
        let mut run = Run::new();
        assert!(run.apply_line("not json").is_empty());
        assert!(
            run.apply_line(r#"{"type":"something_new","x":1}"#)
                .is_empty()
        );
        assert!(run.apply_line("").is_empty());
        assert_eq!(run.stray_lines, 1);
    }

    #[test]
    fn an_error_result_is_an_error() {
        let mut run = Run::new();
        run.apply_line(
            r#"{"type":"result","subtype":"error_max_turns","is_error":false,"result":""}"#,
        );
        assert!(run.is_error);
    }

    #[test]
    fn memory_files_above_a_nested_worktree_are_duplicates() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        let wt = root.join(".concede/worktrees/run");
        std::fs::create_dir_all(wt.join(".claude")).expect("mkdir");
        std::fs::create_dir_all(root.join(".claude")).expect("mkdir");
        for f in ["CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"] {
            std::fs::write(root.join(f), "x").expect("write");
        }
        std::fs::write(wt.join("CLAUDE.md"), "x").expect("write");
        assert_eq!(
            duplicate_memory(root, &wt),
            [root.join("CLAUDE.md"), root.join(".claude/CLAUDE.md")]
        );
        assert!(duplicate_memory(root, root).is_empty());
        assert!(
            duplicate_memory(&wt, root).is_empty(),
            "not inside the repo"
        );
    }

    #[test]
    fn a_run_is_finished_after_the_last_result_with_nothing_running() {
        assert!(Run::from_stream(PROBE).finished());
        let mut run = Run::new();
        run.apply_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a1","name":"Agent","input":{"subagent_type":"coder"}}]}}"#);
        run.apply_line(r#"{"type":"result","subtype":"success","result":"waiting"}"#);
        assert!(!run.finished(), "the coder still runs");
    }

    #[test]
    fn a_tail_reads_only_what_was_added_even_mid_line() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("run.jsonl");
        let lines: Vec<&str> = PROBE.lines().collect();
        let first = format!("{}\n{}", lines[..10].join("\n"), &lines[10][..20]);
        std::fs::write(&path, &first).expect("write");
        let mut tail = RunTail::new(&path);
        assert!(tail.poll().expect("poll"));
        assert!(!tail.poll().expect("poll"), "nothing new");
        let mut rest = lines[10][20..].to_owned();
        rest.push('\n');
        rest.push_str(&lines[11..].join("\n"));
        rest.push('\n');
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open");
        std::io::Write::write_all(&mut file, rest.as_bytes()).expect("append");
        assert!(tail.poll().expect("poll"));
        assert_eq!(tail.run, Run::from_stream(PROBE));
    }

    #[test]
    fn the_latest_run_is_the_newest_file() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(latest_run(dir.path()), None);
        let runs = dir.path().join(".concede/runs");
        std::fs::create_dir_all(&runs).expect("mkdir");
        std::fs::write(runs.join("a.jsonl"), "").expect("write");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(runs.join("b.jsonl"), "").expect("write");
        std::fs::write(runs.join(".gitignore"), "*").expect("write");
        assert_eq!(latest_run(dir.path()), Some(runs.join("b.jsonl")));
    }

    #[test]
    fn chained_commands_get_a_hint() {
        assert!(denial_hint("$ python3 -m unittest; echo done").is_some());
        assert!(denial_hint("$ cargo test | tail").is_some());
        assert_eq!(denial_hint("$ make deploy"), None);
        assert_eq!(denial_hint("WebFetch"), None);
    }

    #[test]
    fn long_commands_are_shortened() {
        assert_eq!(first_line("cargo test"), "cargo test");
        assert_eq!(first_line("a\nb"), "a…");
        assert_eq!(first_line(&"x".repeat(150)).chars().count(), 101);
    }

    #[test]
    fn replay_runner_gives_back_the_stream() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("run.jsonl");
        std::fs::write(&path, PROBE).expect("write");
        let command = ClaudeCommand {
            program: "claude".into(),
            args: Vec::new(),
            cwd: dir.path().to_owned(),
        };
        let mut process = ReplayRunner::new(&path).start(&command).expect("start");
        let mut run = Run::new();
        while let Some(line) = process.next_line() {
            run.apply_line(&line.expect("line"));
        }
        assert!(process.finish().expect("exit").success);
        assert_eq!(run.agents.len(), 3);
    }

    #[test]
    fn a_missing_program_says_how_to_get_it() {
        let command = ClaudeCommand {
            program: "concede-no-such-program".into(),
            args: Vec::new(),
            cwd: std::env::temp_dir(),
        };
        let error = ClaudeRunner.start(&command).err().expect("fails");
        assert!(error.to_string().contains("install Claude Code"));
    }

    #[test]
    fn paths_become_relative_with_either_separator() {
        assert_eq!(relative_to("/r/app", "/r/app/src/a.cs"), "src/a.cs");
        assert_eq!(relative_to("/r/app/", "/r/app/src/a.cs"), "src/a.cs");
        assert_eq!(relative_to("/r/app", "/r/other/a.cs"), "/r/other/a.cs");
        assert_eq!(
            relative_to("/r/app", "/r/application/a.cs"),
            "/r/application/a.cs"
        );
        assert_eq!(
            relative_to("/r/App", "/r/app/a.cs"),
            "/r/app/a.cs",
            "case counts on Unix"
        );
        assert_eq!(
            relative_to(r"C:\dev\app", r"C:\dev\app\src\Orders\A.cs"),
            "src/Orders/A.cs"
        );
        assert_eq!(relative_to(r"c:\Dev\App", r"C:\dev\app\A.cs"), "A.cs");
        assert_eq!(relative_to("C:/dev/app", r"C:\dev\app\A.cs"), "A.cs");
        assert_eq!(
            relative_to(r"C:\dev\app", r"D:\dev\app\A.cs"),
            r"D:\dev\app\A.cs"
        );
    }

    #[test]
    fn a_tail_keeps_a_character_split_across_polls() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.jsonl");
        let line = r#"{"type":"concede","task":"Add → é","team":"solo"}"#.to_owned() + "\n";
        let bytes = line.as_bytes();
        let cut = line.find('→').unwrap() + 1; // inside the arrow's three bytes
        std::fs::write(&path, &bytes[..cut]).unwrap();
        let mut tail = RunTail::new(&path);
        tail.poll().unwrap();
        assert!(tail.run.header.is_none(), "half a line isn't read yet");
        std::fs::write(&path, bytes).unwrap();
        tail.poll().unwrap();
        assert_eq!(
            tail.run.header.as_ref().map(|h| h.task.as_str()),
            Some("Add → é")
        );
    }

    #[test]
    fn programs_are_found_by_extension_in_path_order() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(b.path().join("claude.cmd"), "").unwrap();
        let dirs = || [a.path().to_owned(), b.path().to_owned()];
        let found = find_program("claude", dirs(), &["exe", "cmd"]);
        assert_eq!(found, Some(b.path().join("claude.cmd")));
        std::fs::write(a.path().join("claude.exe"), "").unwrap();
        let found = find_program("claude", dirs(), &["exe", "cmd"]);
        assert_eq!(found, Some(a.path().join("claude.exe")));
        assert_eq!(find_program("nope", dirs(), &["exe"]), None);
    }
}
