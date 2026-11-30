//! The fact-provider seam (ADR 0017): everything the map overlays reduces to **facts
//! attached to nodes**, keyed by a node's stable id (ADR 0016). First-party overlays
//! (structure now; change heat and the story lens in step 5) implement the same
//! [`FactProvider`] contract that third-party MCP extensions will implement later, so the
//! first features are the first extensions.
//!
//! This is deliberately the *seam*, not the whole system: a provider yields facts, and
//! [`Facts`] indexes them by node id for the view to read. Keys are plain strings because
//! extensions define their own; the first-party keys are the `FACT_*` constants here.

use std::collections::BTreeMap;

use crate::components::ComponentMap;

/// A single fact about one node: a numeric value under a string key.
#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    /// The stable id of the node this is about (component id, type id, namespace).
    pub node: String,
    /// What the value measures. First-party keys are the `FACT_*` constants; extensions
    /// use their own.
    pub key: String,
    pub value: f64,
}

impl Fact {
    pub fn new(node: impl Into<String>, key: impl Into<String>, value: f64) -> Self {
        Self {
            node: node.into(),
            key: key.into(),
            value,
        }
    }
}

/// Number of types a node contains.
pub const FACT_TYPES: &str = "types";
/// Number of other components a component depends on (out-degree).
pub const FACT_DEPENDS_ON: &str = "depends_on";
/// Number of components that depend on a component (in-degree).
pub const FACT_DEPENDENTS: &str = "dependents";

/// Something that contributes facts about nodes. In-process now; an MCP extension later
/// (ADR 0017), with the same shape.
pub trait FactProvider {
    /// A stable id for the provider (shown in a connected-overlays list later).
    fn id(&self) -> &str;
    /// The facts this provider knows, each keyed to a node id.
    fn facts(&self) -> Vec<Fact>;
}

/// Facts collected from one or more providers, indexed by node id.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    by_node: BTreeMap<String, Vec<Fact>>,
}

impl Facts {
    /// Collect every provider's facts into one index.
    pub fn from_providers(providers: &[&dyn FactProvider]) -> Self {
        let mut facts = Self::default();
        for provider in providers {
            for fact in provider.facts() {
                facts
                    .by_node
                    .entry(fact.node.clone())
                    .or_default()
                    .push(fact);
            }
        }
        facts
    }

    /// Every fact about a node.
    pub fn for_node(&self, node: &str) -> &[Fact] {
        self.by_node.get(node).map_or(&[], Vec::as_slice)
    }

    /// The value of one node's fact under `key`, if present (the first, if a node has
    /// several under the same key).
    pub fn value(&self, node: &str, key: &str) -> Option<f64> {
        self.for_node(node)
            .iter()
            .find(|f| f.key == key)
            .map(|f| f.value)
    }
}

/// The first-party structure overlay: component sizes and dependency degrees, drawn from a
/// [`ComponentMap`]. The seam step 5's heat/story overlays plug into as more providers.
#[derive(Debug, Clone)]
pub struct StructureFacts {
    facts: Vec<Fact>,
}

impl StructureFacts {
    pub fn from_components(arch: &ComponentMap) -> Self {
        let mut facts = Vec::new();
        for component in &arch.components {
            facts.push(Fact::new(
                &component.id,
                FACT_TYPES,
                component.type_count as f64,
            ));
            facts.push(Fact::new(
                &component.id,
                FACT_DEPENDS_ON,
                arch.depends_on(&component.id).count() as f64,
            ));
            facts.push(Fact::new(
                &component.id,
                FACT_DEPENDENTS,
                arch.dependents(&component.id).count() as f64,
            ));
        }
        Self { facts }
    }
}

impl FactProvider for StructureFacts {
    fn id(&self) -> &str {
        "structure"
    }
    fn facts(&self) -> Vec<Fact> {
        self.facts.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::CodeMap;
    use crate::model::RepoPath;

    fn p(path: &str) -> RepoPath {
        RepoPath::new(path).unwrap()
    }

    #[test]
    fn structure_facts_report_sizes_and_degrees() {
        let map = CodeMap::from_sources([
            (
                p("src/Core/Order.cs"),
                "namespace C { class Order {} class Line {} }",
            ),
            (
                p("src/Web/Ctrl.cs"),
                "using C; namespace W { class Ctrl { Order o; } }",
            ),
        ]);
        let arch = ComponentMap::from_sources(
            [
                (p("src/Core/Core.csproj"), "<Project></Project>"),
                (
                    p("src/Web/Web.csproj"),
                    r#"<Project><ItemGroup><ProjectReference Include="..\Core\Core.csproj"/></ItemGroup></Project>"#,
                ),
            ],
            &map,
        );

        let structure = StructureFacts::from_components(&arch);
        let facts = Facts::from_providers(&[&structure]);

        assert_eq!(facts.value("src/Core/Core.csproj", FACT_TYPES), Some(2.0));
        assert_eq!(facts.value("src/Web/Web.csproj", FACT_TYPES), Some(1.0));
        // Web depends on Core; Core is depended on by Web.
        assert_eq!(
            facts.value("src/Web/Web.csproj", FACT_DEPENDS_ON),
            Some(1.0)
        );
        assert_eq!(
            facts.value("src/Core/Core.csproj", FACT_DEPENDENTS),
            Some(1.0)
        );
        assert_eq!(
            facts.value("src/Core/Core.csproj", FACT_DEPENDS_ON),
            Some(0.0)
        );
    }

    #[test]
    fn unknown_node_or_key_is_none() {
        let facts = Facts::default();
        assert_eq!(facts.value("nope", FACT_TYPES), None);
        assert!(facts.for_node("nope").is_empty());
    }
}
