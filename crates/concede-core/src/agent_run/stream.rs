//! The stream model: Claude Code's `stream-json` events folded into a tree of agents
//! ([`Run`]), and the moments a live view shows ([`RunEvent`]). Pure: no files, no git.

use std::collections::HashMap;

use serde_json::Value;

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

    /// The task's first line: what it was asked to do, without the context a run started
    /// from the map carries below it.
    pub fn title(&self) -> &str {
        self.task.lines().next().unwrap_or(&self.task)
    }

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

pub(super) fn first_line(text: &str) -> String {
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

/// `path` relative to `cwd` with `/` separators, or `path` unchanged when it isn't inside.
/// Claude Code reports Windows paths with `\` and a drive letter (`C:\dev\app\a.cs`), so
/// both separators count, and a Windows path compares without regard to case.
pub(super) fn relative_to(cwd: &str, path: &str) -> String {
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

/// Why a refused shell command might have been refused, for a hint: Claude Code checks every
/// part of a chained command (`a; b`, `a && b`, `a | b`) against the rules on its own.
pub fn denial_hint(what: &str) -> Option<&'static str> {
    let command = what.strip_prefix("$ ")?;
    let chained = [";", "&&", "||", "|", "$(", "`"]
        .iter()
        .any(|op| command.contains(op));
    chained.then_some("each part of a chained command must be allowed on its own")
}
