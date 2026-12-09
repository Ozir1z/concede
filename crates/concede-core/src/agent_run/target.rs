//! Starting an agent from the map (close-the-loop step 5, ADR 0031): what it is pointed at,
//! the task it gets, and which agent runs it.
//!
//! The user selects a node (a type or member at Level 3, a project at Level 1) and types an
//! intent. The agent gets the intent as the first line (it also names the run and its
//! commit) and the node as context below it.

use crate::code_map::{Location, MapNode};
use crate::components::Component;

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
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::CodeMap;
    use crate::model::RepoPath;

    fn order_submit() -> MapNode {
        let path = RepoPath::new("src/Shop/Order.cs").unwrap();
        let source = "namespace Shop.Orders\n{\n    class Order\n    {\n        void Submit()\n        {\n        }\n    }\n}\n";
        let map = CodeMap::from_sources([(path, source)]);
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
