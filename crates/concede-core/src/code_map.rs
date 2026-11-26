//! The structure index behind the Code Map (VISION pillar 2, ADR 0013).
//!
//! An initial read walks the repository's files (through [`ChangeStore::files`]), parses
//! each supported source file with tree-sitter and folds the results into one
//! [`CodeMap`]: namespaces → types → members, each with the file and line span(s) where
//! it is declared. C# is the first (and so far only) language.
//!
//! Merging rules, chosen so the map reads like the program rather than like the file
//! tree:
//! - Namespaces are flattened to their full dotted name (`Acme.Orders`) and merged
//!   across files, so a namespace declared in ten files is one node with ten locations.
//! - Types with the same kind and name in the same scope merge too (`partial class`).
//! - Members never merge: overloads are separate nodes.
//! - Namespaces and types are sorted by name; members keep source order.
//!
//! Building is synchronous and does file I/O: call it from the CLI directly, and from a
//! background task in the app, never on the UI thread.

use std::path::Path;

use serde::Serialize;
use tree_sitter::{Node, Parser};

use crate::change_store::ChangeStore;
use crate::error::Result;
use crate::model::{LineRange, RepoPath};

/// What a [`MapNode`] stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Namespace,
    Class,
    Struct,
    Interface,
    Record,
    Enum,
    Delegate,
    Constructor,
    Destructor,
    Method,
    Property,
    Indexer,
    Operator,
    Field,
    Event,
    EnumMember,
}

impl NodeKind {
    /// Whether this is a namespace (or module, in other languages).
    pub fn is_namespace(self) -> bool {
        self == Self::Namespace
    }

    /// Whether this is a type declaration (class, struct, interface, …).
    pub fn is_type(self) -> bool {
        matches!(
            self,
            Self::Class
                | Self::Struct
                | Self::Interface
                | Self::Record
                | Self::Enum
                | Self::Delegate
        )
    }

    /// Whether this is a member of a type.
    pub fn is_member(self) -> bool {
        !self.is_namespace() && !self.is_type()
    }

    /// A short lowercase label, e.g. `"class"`, `"enum member"`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Namespace => "namespace",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Interface => "interface",
            Self::Record => "record",
            Self::Enum => "enum",
            Self::Delegate => "delegate",
            Self::Constructor => "constructor",
            Self::Destructor => "destructor",
            Self::Method => "method",
            Self::Property => "property",
            Self::Indexer => "indexer",
            Self::Operator => "operator",
            Self::Field => "field",
            Self::Event => "event",
            Self::EnumMember => "enum member",
        }
    }
}

/// Where (part of) a node is declared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Location {
    pub path: RepoPath,
    pub lines: LineRange,
}

/// One node of the map: a namespace, type or member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapNode {
    pub kind: NodeKind,
    /// Display name. Namespaces use their full dotted name; generic types include their
    /// type parameters (`Repository<T>`).
    pub name: String,
    /// Every declaration site: several for merged namespaces and partial types, exactly
    /// one for members.
    pub locations: Vec<Location>,
    pub children: Vec<MapNode>,
}

impl MapNode {
    fn new(kind: NodeKind, name: String, location: Location) -> Self {
        Self {
            kind,
            name,
            locations: vec![location],
            children: Vec::new(),
        }
    }

    /// This node and all its descendants, depth first, parents before children.
    pub fn descendants(&self) -> impl Iterator<Item = &MapNode> {
        let mut stack = vec![self];
        std::iter::from_fn(move || {
            let node = stack.pop()?;
            stack.extend(node.children.iter().rev());
            Some(node)
        })
    }
}

/// A file that could only be mapped partly, or not at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapProblem {
    pub path: RepoPath,
    pub message: String,
}

/// The structure of a repository: the model behind the Code Map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CodeMap {
    /// Top-level nodes: namespaces first, then types declared outside any namespace.
    pub roots: Vec<MapNode>,
    /// The source files that were read, sorted.
    pub files: Vec<RepoPath>,
    /// Files with syntax errors (mapped partly) or that couldn't be read.
    pub problems: Vec<MapProblem>,
}

impl CodeMap {
    /// Read every supported source file in the repository and build its map.
    pub fn build(vcs: &impl ChangeStore) -> Result<Self> {
        let files = vcs.files()?;
        Ok(Self::from_disk(vcs.root(), &files))
    }

    /// Build the map from `files` under `root`, skipping unsupported languages. Files
    /// that can't be read become [`MapProblem`]s rather than errors.
    pub fn from_disk(root: &Path, files: &[RepoPath]) -> Self {
        let mut builder = CodeMapBuilder::new();
        for path in files.iter().filter(|p| Language::for_path(p).is_some()) {
            match std::fs::read_to_string(root.join(path.as_str())) {
                Ok(source) => builder.add_file(path.clone(), &source),
                Err(err) => builder.problem(path.clone(), format!("could not read: {err}")),
            }
        }
        builder.finish()
    }

    /// Build the map from in-memory sources (path, text); handy for tests and for files
    /// with unsaved edits.
    pub fn from_sources<'a>(sources: impl IntoIterator<Item = (RepoPath, &'a str)>) -> Self {
        let mut builder = CodeMapBuilder::new();
        for (path, source) in sources {
            if Language::for_path(&path).is_some() {
                builder.add_file(path, source);
            }
        }
        builder.finish()
    }

    /// Every node in the map, depth first.
    pub fn nodes(&self) -> impl Iterator<Item = &MapNode> {
        self.roots.iter().flat_map(MapNode::descendants)
    }

    /// The node at `path` (child indices from the roots), if it exists.
    pub fn node(&self, path: &[usize]) -> Option<&MapNode> {
        let (&first, rest) = path.split_first()?;
        let mut node = self.roots.get(first)?;
        for &index in rest {
            node = node.children.get(index)?;
        }
        Some(node)
    }

    /// The nodes from the root down to `path`, inclusive (empty if `path` is invalid).
    pub fn ancestry(&self, path: &[usize]) -> Vec<&MapNode> {
        (1..=path.len())
            .map_while(|depth| self.node(&path[..depth]))
            .collect()
    }

    /// Where keyboard movement `step` from `path` lands, or `None` when there is
    /// nowhere to go (first/last sibling, a leaf, a root). Movement follows the tree:
    /// siblings, first child, parent (ADR 0014).
    pub fn step(&self, path: &[usize], step: MapStep) -> Option<Vec<usize>> {
        let (&last, parent) = path.split_last()?;
        let siblings = match parent {
            [] => self.roots.len(),
            _ => self.node(parent)?.children.len(),
        };
        let mut next = path.to_vec();
        match step {
            MapStep::Next if last + 1 < siblings => next[parent.len()] = last + 1,
            MapStep::Prev if last > 0 && last < siblings => next[parent.len()] = last - 1,
            MapStep::Into if !self.node(path)?.children.is_empty() => next.push(0),
            MapStep::Out if !parent.is_empty() => {
                next.pop();
            }
            _ => return None,
        }
        Some(next)
    }
}

/// A keyboard movement on the map: see [`CodeMap::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapStep {
    /// The next sibling.
    Next,
    /// The previous sibling.
    Prev,
    /// The first child.
    Into,
    /// The parent.
    Out,
}

/// A source language the map understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    CSharp,
}

impl Language {
    /// The language of a file, from its extension; `None` when unsupported.
    pub fn for_path(path: &RepoPath) -> Option<Self> {
        let (_, ext) = path.as_str().rsplit_once('.')?;
        ext.eq_ignore_ascii_case("cs").then_some(Self::CSharp)
    }
}

/// Accumulates parsed files into a [`CodeMap`].
struct CodeMapBuilder {
    /// One parser reused for every file; creating parsers is cheap but not free.
    parser: Option<Parser>,
    /// Namespace nodes keyed by full name (kept as a Vec: few namespaces, stable order).
    namespaces: Vec<MapNode>,
    /// Types declared outside any namespace.
    global: Vec<MapNode>,
    files: Vec<RepoPath>,
    problems: Vec<MapProblem>,
}

impl CodeMapBuilder {
    fn new() -> Self {
        let mut parser = Parser::new();
        // Only fails when the grammar was generated for an incompatible tree-sitter ABI,
        // which the dependency versions rule out; report it per file rather than panic.
        let parser = parser
            .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
            .is_ok()
            .then_some(parser);
        Self {
            parser,
            namespaces: Vec::new(),
            global: Vec::new(),
            files: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn problem(&mut self, path: RepoPath, message: String) {
        self.problems.push(MapProblem { path, message });
    }

    fn add_file(&mut self, path: RepoPath, source: &str) {
        self.files.push(path.clone());
        let Some(tree) = self.parser.as_mut().and_then(|p| p.parse(source, None)) else {
            self.problem(path, "the C# parser is unavailable".into());
            return;
        };
        let root = tree.root_node();
        if root.has_error() {
            self.problem(path.clone(), "syntax errors; mapped partly".into());
        }
        let mut file = FileOutline {
            path,
            src: source.as_bytes(),
            namespaces: Vec::new(),
            types: Vec::new(),
        };
        file.walk_unit(root);
        for (name, location) in file.namespaces {
            let node = MapNode::new(NodeKind::Namespace, name, location);
            merge_into(&mut self.namespaces, node);
        }
        for (namespace, ty) in file.types {
            match namespace {
                None => merge_into(&mut self.global, ty),
                Some(name) => {
                    // walk_unit records every namespace before its types, so it exists.
                    if let Some(ns) = self.namespaces.iter_mut().find(|n| n.name == name) {
                        merge_into(&mut ns.children, ty);
                    }
                }
            }
        }
    }

    fn finish(mut self) -> CodeMap {
        self.namespaces.sort_by(|a, b| a.name.cmp(&b.name));
        let mut roots = self.namespaces;
        roots.append(&mut self.global);
        for node in &mut roots {
            sort_types(node);
        }
        // A namespace may be declared and only contain other namespaces; keep it only if
        // it holds something itself, so `namespace Acme { namespace Orders {…} }` shows
        // one `Acme.Orders` node rather than an empty `Acme` next to it.
        roots.retain(|n| !n.kind.is_namespace() || !n.children.is_empty());
        self.files.sort();
        CodeMap {
            roots,
            files: self.files,
            problems: self.problems,
        }
    }
}

/// Merge `node` into `siblings`: namespaces and types with the same kind and name combine
/// (locations and children), members are appended.
fn merge_into(siblings: &mut Vec<MapNode>, node: MapNode) {
    if !node.kind.is_member()
        && let Some(existing) = siblings
            .iter_mut()
            .find(|s| s.kind == node.kind && s.name == node.name)
    {
        existing.locations.extend(node.locations);
        existing.locations.sort();
        for child in node.children {
            merge_into(&mut existing.children, child);
        }
        return;
    }
    siblings.push(node);
}

/// Sort type children by name, recursively; members stay in source order. The sort is
/// stable, so types interleaved with members keep their relative position to them.
fn sort_types(node: &mut MapNode) {
    let (mut types, members): (Vec<_>, Vec<_>) = std::mem::take(&mut node.children)
        .into_iter()
        .partition(|c| c.kind.is_type());
    types.sort_by(|a, b| a.name.cmp(&b.name));
    for ty in &mut types {
        sort_types(ty);
    }
    // Members first, then nested types: reads like a class body with helpers at the end.
    node.children = members;
    node.children.append(&mut types);
}

/// The declarations found in one file, before merging into the map.
struct FileOutline<'a> {
    path: RepoPath,
    src: &'a [u8],
    /// Namespaces declared in this file, with their full names.
    namespaces: Vec<(String, Location)>,
    /// Top-level types, with the full name of the namespace they're in (if any).
    types: Vec<(Option<String>, MapNode)>,
}

impl FileOutline<'_> {
    fn location(&self, node: Node) -> Location {
        Location {
            path: self.path.clone(),
            lines: lines_of(node),
        }
    }

    fn text(&self, node: Node) -> String {
        node.utf8_text(self.src).unwrap_or("?").to_owned()
    }

    fn field_text(&self, node: Node, field: &str) -> Option<String> {
        node.child_by_field_name(field).map(|n| self.text(n))
    }

    /// Walk the top level of a file (`compilation_unit`).
    fn walk_unit(&mut self, unit: Node) {
        // A file-scoped namespace (`namespace Acme;`) applies to the declarations after
        // it, which tree-sitter parses as its siblings.
        let mut file_scoped: Option<String> = None;
        let mut cursor = unit.walk();
        for child in unit.named_children(&mut cursor) {
            if child.kind() == "file_scoped_namespace_declaration" {
                let name = self.namespace_name(child, None);
                let lines = LineRange {
                    start: lines_of(child).start,
                    end: lines_of(unit).end.max(lines_of(child).start),
                };
                self.namespaces.push((
                    name.clone(),
                    Location {
                        path: self.path.clone(),
                        lines,
                    },
                ));
                file_scoped = Some(name);
            } else {
                self.walk_declaration(child, file_scoped.as_deref());
            }
        }
    }

    /// A declaration at namespace level (or inside an error-recovery node).
    fn walk_declaration(&mut self, node: Node, namespace: Option<&str>) {
        match node.kind() {
            "namespace_declaration" => {
                let name = self.namespace_name(node, namespace);
                self.namespaces.push((name.clone(), self.location(node)));
                if let Some(body) = node.child_by_field_name("body") {
                    let mut cursor = body.walk();
                    for child in body.named_children(&mut cursor) {
                        self.walk_declaration(child, Some(&name));
                    }
                }
            }
            // tree-sitter wraps unparseable regions in ERROR nodes; declarations inside
            // are still worth showing.
            "ERROR" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.walk_declaration(child, namespace);
                }
            }
            _ => {
                if let Some(ty) = self.type_node(node) {
                    self.types.push((namespace.map(str::to_owned), ty));
                }
            }
        }
    }

    fn namespace_name(&self, node: Node, parent: Option<&str>) -> String {
        let own: String = self
            .field_text(node, "name")
            .unwrap_or_else(|| "?".into())
            .split_whitespace()
            .collect();
        match parent {
            Some(parent) => format!("{parent}.{own}"),
            None => own,
        }
    }

    /// A type declaration with its members and nested types, or `None` if `node` isn't
    /// a type declaration.
    fn type_node(&self, node: Node) -> Option<MapNode> {
        let kind = match node.kind() {
            "class_declaration" => NodeKind::Class,
            "struct_declaration" => NodeKind::Struct,
            "interface_declaration" => NodeKind::Interface,
            "record_declaration" => NodeKind::Record,
            "enum_declaration" => NodeKind::Enum,
            "delegate_declaration" => NodeKind::Delegate,
            _ => return None,
        };
        let mut name = self.field_text(node, "name").unwrap_or_else(|| "?".into());
        let mut cursor = node.walk();
        if let Some(params) = node
            .named_children(&mut cursor)
            .find(|c| c.kind() == "type_parameter_list")
        {
            name.push_str(&self.text(params).split_whitespace().collect::<String>());
        }
        let mut ty = MapNode::new(kind, name, self.location(node));
        if let Some(body) = node.child_by_field_name("body") {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match self.type_node(child) {
                    Some(nested) => ty.children.push(nested),
                    None => ty.children.extend(self.members(child)),
                }
            }
        }
        Some(ty)
    }

    /// The members a declaration inside a type body introduces (a field declaration can
    /// declare several: `int a, b;`).
    fn members(&self, node: Node) -> Vec<MapNode> {
        let location = self.location(node);
        let one = |kind, name: String| vec![MapNode::new(kind, name, location.clone())];
        let name = || self.field_text(node, "name").unwrap_or_else(|| "?".into());
        match node.kind() {
            "method_declaration" => one(NodeKind::Method, name()),
            "constructor_declaration" => one(NodeKind::Constructor, name()),
            "destructor_declaration" => one(NodeKind::Destructor, format!("~{}", name())),
            "property_declaration" => one(NodeKind::Property, name()),
            "event_declaration" => one(NodeKind::Event, name()),
            "indexer_declaration" => one(NodeKind::Indexer, "this[]".into()),
            "enum_member_declaration" => one(NodeKind::EnumMember, name()),
            "operator_declaration" => {
                let op = self.field_text(node, "operator").unwrap_or_default();
                one(NodeKind::Operator, format!("operator {op}"))
            }
            "conversion_operator_declaration" => {
                let ty = self.field_text(node, "type").unwrap_or_default();
                one(NodeKind::Operator, format!("operator {ty}"))
            }
            "field_declaration" | "event_field_declaration" => {
                let kind = if node.kind() == "field_declaration" {
                    NodeKind::Field
                } else {
                    NodeKind::Event
                };
                let mut cursor = node.walk();
                let Some(decl) = node
                    .named_children(&mut cursor)
                    .find(|c| c.kind() == "variable_declaration")
                else {
                    return Vec::new();
                };
                let mut cursor = decl.walk();
                decl.named_children(&mut cursor)
                    .filter(|c| c.kind() == "variable_declarator")
                    .filter_map(|c| self.field_text(c, "name"))
                    .map(|name| MapNode::new(kind, name, location.clone()))
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

/// The 1-based, inclusive lines a syntax node covers.
fn lines_of(node: Node) -> LineRange {
    let start = node.start_position().row as u32 + 1;
    let end_pos = node.end_position();
    // A node that ends right after a newline ends on the previous line.
    let end_row = if end_pos.column == 0 && end_pos.row > node.start_position().row {
        end_pos.row - 1
    } else {
        end_pos.row
    };
    LineRange {
        start,
        end: (end_row as u32 + 1).max(start),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(path: &str) -> RepoPath {
        RepoPath::new(path).unwrap()
    }

    fn map(files: &[(&str, &str)]) -> CodeMap {
        CodeMap::from_sources(files.iter().map(|(path, src)| (p(path), *src)))
    }

    /// A compact outline for assertions: `kind name` per node, indented by depth.
    fn outline(map: &CodeMap) -> String {
        fn go(node: &MapNode, depth: usize, out: &mut String) {
            out.push_str(&format!(
                "{}{} {}\n",
                "  ".repeat(depth),
                node.kind.label(),
                node.name
            ));
            for child in &node.children {
                go(child, depth + 1, out);
            }
        }
        let mut out = String::new();
        for root in &map.roots {
            go(root, 0, &mut out);
        }
        out
    }

    fn find<'a>(map: &'a CodeMap, name: &str) -> &'a MapNode {
        map.nodes().find(|n| n.name == name).unwrap()
    }

    const ORDER: &str = "\
using System;

namespace Shop.Orders
{
    public enum OrderStatus { Open, Paid }

    public class Order
    {
        private readonly int id, version;
        public string Customer { get; set; }
        public event EventHandler Changed;

        public Order(int id) { this.id = id; }

        public decimal Total()
        {
            return 0m;
        }

        public decimal Total(decimal tax) => tax;

        public class Line { public int Qty; }
    }
}
";

    #[test]
    fn maps_namespaces_types_and_members() {
        let map = map(&[("src/Order.cs", ORDER)]);
        assert_eq!(
            outline(&map),
            "\
namespace Shop.Orders
  class Order
    field id
    field version
    property Customer
    event Changed
    constructor Order
    method Total
    method Total
    class Line
      field Qty
  enum OrderStatus
    enum member Open
    enum member Paid
"
        );
        assert!(map.problems.is_empty());
        assert_eq!(map.files, vec![p("src/Order.cs")]);
    }

    #[test]
    fn records_one_based_inclusive_line_spans() {
        let map = map(&[("src/Order.cs", ORDER)]);
        let lines = |name: &str| {
            let node = find(&map, name);
            assert_eq!(node.locations.len(), 1, "{name}");
            node.locations[0].lines
        };
        assert_eq!(lines("Shop.Orders"), LineRange::new(3, 24).unwrap());
        assert_eq!(lines("Order"), LineRange::new(7, 23).unwrap());
        assert_eq!(lines("Customer"), LineRange::line(10).unwrap());
        // The first `Total` overload spans its block body.
        let total = map.nodes().find(|n| n.name == "Total").unwrap();
        assert_eq!(total.locations[0].lines, LineRange::new(15, 18).unwrap());
    }

    #[test]
    fn file_scoped_and_nested_namespaces_use_full_names() {
        let map = map(&[
            ("a.cs", "namespace Shop.Billing;\n\nclass Invoice {}\n"),
            (
                "b.cs",
                "namespace Shop { namespace Orders { class Cart {} } }\n",
            ),
        ]);
        assert_eq!(
            outline(&map),
            "namespace Shop.Billing\n  class Invoice\nnamespace Shop.Orders\n  class Cart\n"
        );
        // The file-scoped namespace runs to the end of the file.
        let billing = find(&map, "Shop.Billing");
        assert_eq!(billing.locations[0].lines, LineRange::new(1, 3).unwrap());
    }

    #[test]
    fn merges_namespaces_and_partial_types_across_files() {
        let map = map(&[
            (
                "b.cs",
                "namespace App { partial class Svc { void B() {} } }\n",
            ),
            (
                "a.cs",
                "namespace App { partial class Svc { void A() {} } class Zed {} }\n",
            ),
        ]);
        assert_eq!(
            outline(&map),
            "namespace App\n  class Svc\n    method B\n    method A\n  class Zed\n"
        );
        let svc = find(&map, "Svc");
        let paths: Vec<_> = svc.locations.iter().map(|l| l.path.as_str()).collect();
        assert_eq!(paths, vec!["a.cs", "b.cs"]);
        assert_eq!(find(&map, "App").locations.len(), 2);
    }

    #[test]
    fn global_types_come_after_namespaces_and_generics_keep_parameters() {
        let map = map(&[(
            "x.cs",
            "class Program {}\ninterface IRepo<T, K> { T Get(K key); }\nnamespace N { record R(int A); }\n",
        )]);
        assert_eq!(
            outline(&map),
            "namespace N\n  record R\nclass Program\ninterface IRepo<T,K>\n  method Get\n"
        );
    }

    #[test]
    fn syntax_errors_still_map_what_parses() {
        let map = map(&[(
            "broken.cs",
            "namespace N {\n  class Good { void Ok() {} }\n  class Bad { void Oops( {\n}\n",
        )]);
        assert_eq!(map.problems.len(), 1);
        assert_eq!(map.problems[0].path, p("broken.cs"));
        assert!(map.nodes().any(|n| n.name == "Good"), "{}", outline(&map));
    }

    #[test]
    fn steps_follow_the_tree() {
        let map = map(&[("src/Order.cs", ORDER)]);
        let name = |path: &[usize]| map.node(path).map(|n| n.name.as_str());
        // roots: [Shop.Orders]; Shop.Orders: [Order, OrderStatus]; Order: 7 members + Line
        assert_eq!(name(&[0]), Some("Shop.Orders"));
        assert_eq!(map.step(&[0], MapStep::Next), None);
        assert_eq!(map.step(&[0], MapStep::Out), None);
        assert_eq!(map.step(&[0], MapStep::Into), Some(vec![0, 0]));
        assert_eq!(name(&[0, 1]), Some("OrderStatus"));
        assert_eq!(map.step(&[0, 0], MapStep::Next), Some(vec![0, 1]));
        assert_eq!(map.step(&[0, 1], MapStep::Next), None);
        assert_eq!(map.step(&[0, 1], MapStep::Prev), Some(vec![0, 0]));
        assert_eq!(map.step(&[0, 0], MapStep::Prev), None);
        assert_eq!(map.step(&[0, 0, 2], MapStep::Out), Some(vec![0, 0]));
        // A member is a leaf.
        assert_eq!(name(&[0, 0, 2]), Some("Customer"));
        assert_eq!(map.step(&[0, 0, 2], MapStep::Into), None);
        // Invalid paths go nowhere.
        assert_eq!(map.step(&[], MapStep::Next), None);
        assert_eq!(map.step(&[5, 0], MapStep::Into), None);
        let names: Vec<_> = map
            .ancestry(&[0, 0, 7, 0])
            .iter()
            .map(|n| n.name.as_str())
            .collect();
        assert_eq!(names, vec!["Shop.Orders", "Order", "Line", "Qty"]);
    }

    #[test]
    fn ignores_unsupported_files() {
        let map = map(&[("README.md", "# hi"), ("lib.rs", "struct X;")]);
        assert!(map.roots.is_empty());
        assert!(map.files.is_empty());
    }

    #[test]
    fn builds_from_a_repository() {
        let repo = crate::git::tests::TestRepo::new();
        repo.write("src/Order.cs", ORDER);
        repo.write("notes.txt", "not code");
        repo.commit_all("init");
        repo.write("src/New.cs", "namespace Shop.Orders { class Refund {} }\n");

        let map = CodeMap::build(&repo.store()).unwrap();
        assert_eq!(map.files, vec![p("src/New.cs"), p("src/Order.cs")]);
        let orders = find(&map, "Shop.Orders");
        let types: Vec<_> = orders.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(types, vec!["Order", "OrderStatus", "Refund"]);
    }
}
