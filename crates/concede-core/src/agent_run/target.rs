//! Starting an agent from the map (close-the-loop step 5, ADR 0031): what it is pointed at,
//! the task it gets, and which agent runs it.
//!
//! The user selects a node (a type or member at Level 3, a project at Level 1) and types an
//! intent. The agent gets the intent as the first line (it also names the run and its
//! commit) and the node as context below it.

use std::path::Path;

use crate::agent_team::{TeamFile, TeamOverrides};
use crate::code_map::{CodeMap, Location, MapNode};
use crate::components::Component;
use crate::concede::Concede;

use super::fake::FakeRunner;
use super::process::ClaudeRunner;
use super::session::{RunOutcome, RunSession};

/// What the agent is pointed at: the node selected on the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeTarget {
    /// `class`, `method`, `project`, …
    pub kind: String,
    /// The qualified name (`Shop.Orders.Order.Submit`) or the project's name.
    pub name: String,
    /// The short name a search finds it by (`Submit`).
    pub short: String,
    /// The project it belongs to, if known.
    pub component: Option<String>,
    /// Where it's declared (the first site of a partial type; a project's file).
    pub location: Option<Location>,
    /// Where types it uses are declared (a few; empty when unknown). The fake agent reads
    /// the first, like a real agent looking up what it works with.
    pub uses: Vec<Location>,
}

impl NodeTarget {
    /// A namespace, type or member from the code map, in `component` (a project name).
    pub fn from_node(node: &MapNode, component: Option<&str>) -> Self {
        let id = if node.id.is_empty() {
            &node.name
        } else {
            &node.id
        };
        Self {
            kind: node.kind.label().to_owned(),
            name: id.clone(),
            short: short_name(&node.name).to_owned(),
            component: component.map(str::to_owned),
            location: node.locations.first().cloned(),
            uses: Vec::new(),
        }
    }

    /// Fill in [`NodeTarget::uses`] from `map`: the types the node (or, for a member, its
    /// type) depends on, at most [`MAX_USES`], other files first.
    pub fn with_uses(mut self, map: &CodeMap) -> Self {
        let id = self.name.as_str();
        let own = self.location.as_ref().map(|l| l.path.clone());
        let mut found: Vec<Location> = map
            .edges
            .iter()
            .filter(|e| e.from == id || id.starts_with(&format!("{}.", e.from)))
            .filter_map(|e| map.nodes().find(|n| n.id == e.to))
            .filter_map(|n| n.locations.first().cloned())
            .collect();
        found.sort_by_key(|l| Some(&l.path) == own.as_ref());
        found.dedup();
        found.truncate(MAX_USES);
        self.uses = found;
        self
    }

    /// A project (a Level 1 box).
    pub fn from_component(component: &Component) -> Self {
        Self {
            kind: "project".to_owned(),
            name: component.name.clone(),
            short: component.name.clone(),
            component: None,
            location: crate::model::LineRange::new(1, 1)
                .ok()
                .map(|lines| Location {
                    path: component.project_file.clone(),
                    lines,
                }),
            uses: Vec::new(),
        }
    }

    /// One line for the prompt overlay: `class CatalogItem · ApplicationCore`.
    pub fn label(&self) -> String {
        let mut label = format!("{} {}", self.kind, self.short);
        if let Some(component) = &self.component {
            label.push_str(" · ");
            label.push_str(component);
        }
        label
    }
}

/// How many [`NodeTarget::uses`] are kept.
pub const MAX_USES: usize = 3;

/// `Repository<T>` → `Repository`, `Shop.Orders` → `Orders`.
fn short_name(name: &str) -> &str {
    let name = name.split('<').next().unwrap_or(name);
    name.rsplit('.').next().unwrap_or(name)
}

/// The task an agent started from the map gets: the intent, then the node as context.
pub fn task_prompt(intent: &str, target: Option<&NodeTarget>) -> String {
    let intent = intent.trim();
    let Some(target) = target else {
        return intent.to_owned();
    };
    let mut prompt = format!(
        "{intent}\n\nContext: this was started from Concede's code map, on the {} `{}`",
        target.kind, target.name
    );
    if let Some(component) = &target.component {
        prompt.push_str(&format!(" in the project {component}"));
    }
    if let Some(location) = &target.location {
        let lines = &location.lines;
        if target.kind == "project" {
            prompt.push_str(&format!(" ({})", location.path.as_str()));
        } else if lines.start == lines.end {
            prompt.push_str(&format!(
                ", declared at {} line {}",
                location.path.as_str(),
                lines.start
            ));
        } else {
            prompt.push_str(&format!(
                ", declared at {} lines {}-{}",
                location.path.as_str(),
                lines.start,
                lines.end
            ));
        }
    }
    prompt.push_str(". Start there.");
    prompt
}

/// Which agent a run started from the map uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    /// Claude Code (`claude` on PATH).
    Claude,
    /// The fake agent: no model, no tokens ([`super::FakeRunner`]).
    Fake,
}

impl AgentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Fake => "fake agent",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Claude => Self::Fake,
            Self::Fake => Self::Claude,
        }
    }
}

/// Environment variable choosing the agent: `fake` or `claude`.
pub const AGENT_VAR: &str = "CONCEDE_AGENT";

/// The agent to offer first: `$CONCEDE_AGENT` when it names one, else Claude Code when
/// it's installed, else the fake agent (ADR 0023 §7).
pub fn default_agent(env: Option<&str>, claude_installed: bool) -> AgentKind {
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("fake") => AgentKind::Fake,
        Some("claude") => AgentKind::Claude,
        _ if claude_installed => AgentKind::Claude,
        _ => AgentKind::Fake,
    }
}

/// [`default_agent`] from the environment and PATH. Looks at the disk: not on a UI thread.
pub fn choose_agent() -> AgentKind {
    let env = std::env::var(AGENT_VAR).ok();
    default_agent(env.as_deref(), super::process::claude_installed())
}

/// A run started from the map: the intent, the node, the agent and where it works.
#[derive(Debug, Clone)]
pub struct MapRun {
    pub intent: String,
    pub target: Option<NodeTarget>,
    pub agent: AgentKind,
    /// In the checkout itself instead of a worktree and branch of its own.
    pub here: bool,
    /// The fake agent's pause between turns (`fake_pace()` reads the user's choice).
    pub pace: std::time::Duration,
}

/// How a [`MapRun`] ended.
#[derive(Debug, Clone)]
pub struct MapRunEnd {
    pub session: RunSession,
    pub outcome: RunOutcome,
    /// The agent's final answer, if it gave one.
    pub result: Option<String>,
    pub is_error: bool,
}

impl MapRun {
    /// Run it from start to end in the repository at `root`, with the team from its
    /// `.concede/agents.toml` (none: one agent). `timestamp` (`YYYYMMDD-HHMMSS`) names the
    /// run; `on_begun` hears once its folder exists, before the agent starts. Blocks for the
    /// whole run: call it on a thread of its own.
    pub fn run(
        &self,
        root: &Path,
        timestamp: &str,
        on_begun: impl FnOnce(&RunSession),
    ) -> std::result::Result<MapRunEnd, String> {
        // Absolute: git resolves the worktree's path against the repository, so a relative
        // root (`concede-app scratch/repo`) would nest the worktree inside itself, and the
        // stream's `cwd` must name the folder from anywhere.
        let root = std::path::absolute(root).map_err(|e| format!("{}: {e}", root.display()))?;
        let root = root.as_path();
        let concede = Concede::open(root).map_err(|e| e.to_string())?;
        let mut team = TeamFile::load(root)
            .and_then(|file| file.resolve(&TeamOverrides::default()))
            .map_err(|e| format!("{}: {e}", crate::agent_team::TEAM_CONFIG))?;
        let task = task_prompt(&self.intent, self.target.as_ref());
        let session = RunSession::new(&concede, &task, &mut team, self.here, timestamp)
            .map_err(|e| e.to_string())?;
        session.begin(&concede).map_err(|e| e.to_string())?;
        on_begun(&session);
        let run = match (self.agent, &self.target) {
            (AgentKind::Fake, target) => {
                let mut runner = match target {
                    Some(target) => FakeRunner::for_node(target.clone(), &self.intent),
                    None => FakeRunner::new(&node_script_without_target(&self.intent)),
                };
                runner.delay = self.pace;
                session.follow(&concede, &runner, |_, _| {})
            }
            (AgentKind::Claude, _) => session.follow(&concede, &ClaudeRunner, |_, _| {}),
        }
        .map_err(|e| e.to_string())?;
        let outcome = session.finish(&concede, &run);
        Ok(MapRunEnd {
            session,
            outcome,
            result: run.result.clone(),
            is_error: run.is_error,
        })
    }
}

/// The fake agent's whole script when nothing is selected: it says so and stops.
fn node_script_without_target(intent: &str) -> String {
    let say = format!(
        "I'm the fake agent (no model). Select a type, member or project first, then \"{}\".",
        intent.lines().next().unwrap_or("").trim()
    );
    [
        serde_json::json!({"type": "system", "subtype": "init", "cwd": ".", "model": "fake"}),
        serde_json::json!({"type": "assistant", "message": {"id": "fake-1", "model": "fake",
            "content": [{"type": "text", "text": say}]}}),
        serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
            "result": say}),
    ]
    .map(|v| v.to_string())
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::CodeMap;
    use crate::model::RepoPath;

    #[test]
    fn a_target_knows_what_it_uses() {
        let files = [
            ("Item.cs", "namespace S { class Item { } }"),
            (
                "Order.cs",
                "namespace S { class Order { Item Get() { return null; } } }",
            ),
        ];
        let map =
            CodeMap::from_sources(files.iter().map(|(p, s)| (RepoPath::new(*p).unwrap(), *s)));
        let order = map.nodes().find(|n| n.id == "S.Order").unwrap();
        let target = NodeTarget::from_node(order, None).with_uses(&map);
        let paths: Vec<&str> = target.uses.iter().map(|l| l.path.as_str()).collect();
        assert_eq!(paths, ["Item.cs"]);
        let item = map.nodes().find(|n| n.id == "S.Item").unwrap();
        assert!(
            NodeTarget::from_node(item, None)
                .with_uses(&map)
                .uses
                .is_empty()
        );
    }

    const ORDER: &str = "namespace Shop.Orders\n{\n    class Order\n    {\n        void Submit()\n        {\n        }\n    }\n}\n";

    fn order_submit() -> MapNode {
        let path = RepoPath::new("src/Shop/Order.cs").unwrap();
        let map = CodeMap::from_sources([(path, ORDER)]);
        let order = &map.roots[0].children[0];
        order.children[0].clone()
    }

    #[test]
    fn the_prompt_starts_with_the_intent_and_names_the_node() {
        let submit = order_submit();
        let target = NodeTarget::from_node(&submit, Some("Shop"));
        assert_eq!(target.label(), "method Submit · Shop");
        let prompt = task_prompt("  Add a retry  ", Some(&target));
        assert_eq!(prompt.lines().next(), Some("Add a retry"));
        assert!(
            prompt.ends_with(
                "on the method `Shop.Orders.Order.Submit` in the project Shop, declared at \
                 src/Shop/Order.cs lines 5-7. Start there."
            ),
            "{prompt}"
        );
        assert_eq!(task_prompt("Just this", None), "Just this");
    }

    #[test]
    fn a_fake_map_run_marks_the_node_and_commits_on_its_branch() {
        let repo = crate::git::tests::TestRepo::new();
        repo.write("src/Shop/Order.cs", ORDER);
        repo.commit_all("base");
        let path = RepoPath::new("src/Shop/Order.cs").unwrap();
        let map = CodeMap::from_sources([(path, ORDER)]);
        let order = &map.roots[0].children[0];
        let start = MapRun {
            intent: "Add a retry".to_owned(),
            target: Some(NodeTarget::from_node(order, Some("Shop"))),
            agent: AgentKind::Fake,
            here: false,
            pace: std::time::Duration::ZERO,
        };
        let mut begun = None;
        let end = start
            .run(repo.path(), "20261209-120000", |s| {
                begun = Some(s.id.clone())
            })
            .unwrap();
        assert_eq!(begun.as_deref(), Some(end.session.id.as_str()));
        assert!(end.session.id.ends_with("add-a-retry"));
        assert!(end.outcome.committed.is_some(), "{:?}", end.outcome);
        let committed = repo.git(&[
            "show",
            &format!("{}:src/Shop/Order.cs", end.session.paths.branch),
        ]);
        assert!(
            committed.contains("class Order // TODO(fake agent): Add a retry"),
            "{committed}"
        );
        assert!(!end.is_error);
    }

    #[test]
    fn short_names_drop_namespaces_and_type_parameters() {
        assert_eq!(short_name("Repository<T>"), "Repository");
        assert_eq!(short_name("Shop.Orders"), "Orders");
        assert_eq!(short_name("Submit"), "Submit");
    }

    #[test]
    fn the_agent_is_claude_when_installed_unless_asked_otherwise() {
        assert_eq!(default_agent(None, true), AgentKind::Claude);
        assert_eq!(default_agent(None, false), AgentKind::Fake);
        assert_eq!(default_agent(Some(" Fake "), true), AgentKind::Fake);
        assert_eq!(default_agent(Some("claude"), false), AgentKind::Claude);
        assert_eq!(default_agent(Some("other"), false), AgentKind::Fake);
        assert_eq!(AgentKind::Fake.other(), AgentKind::Claude);
    }
}
