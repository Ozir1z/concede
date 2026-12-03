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
//! The map also carries type-level **edges** ("`OrderService` uses `Order`", ADR 0016):
//! capitalised identifiers inside a type, resolved against the map's own types by
//! enclosing scope, then `using` directives, then a repo-wide unique name. Ambiguous
//! names are skipped — a missing edge is better than a wrong one. LSP will make this
//! exact later; tree-sitter gets the shape right now.
//!
//! Building is synchronous and does file I/O: call it from the CLI directly, and from a
//! background task in the app, never on the UI thread.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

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
    /// Stable qualified id: `Shop.Orders` for a namespace, `Shop.Orders.Order` for a
    /// type (nested: `Shop.Orders.Order.Line`), `Shop.Orders.Order.Submit` for a member
    /// (overloads share an id). Edges refer to types by id.
    pub id: String,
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
            id: String::new(),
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

/// A type-level dependency: `from` mentions `to` (both type ids), `count` times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub count: u32,
    /// Where the mentions are (one line each), capped at [`MAX_EDGE_SITES`].
    pub sites: Vec<Location>,
}

/// How many mention sites an [`Edge`] keeps; `count` still counts them all.
pub const MAX_EDGE_SITES: usize = 10;

/// The structure of a repository: the model behind the Code Map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CodeMap {
    /// Top-level nodes: namespaces first, then types declared outside any namespace.
    pub roots: Vec<MapNode>,
    /// Type-to-type dependencies, sorted by (`from`, `to`).
    pub edges: Vec<Edge>,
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

    /// Build the map from `files` under `root`, skipping unsupported languages and
    /// generated code. Files that can't be read become [`MapProblem`]s rather than errors.
    ///
    /// Files are read and parsed in parallel (each worker has its own parser; a file's
    /// parse only looks at that file), then merged in the original order, so the map is
    /// the same as a sequential build. This is the bulk of opening a repository.
    pub fn from_disk(root: &Path, files: &[RepoPath]) -> Self {
        let mapped: Vec<&RepoPath> = files
            .iter()
            .filter(|p| Language::for_path(p).is_some() && !is_generated_name(p))
            .collect();
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .clamp(1, 16)
            .min(mapped.len().max(1));
        let next = AtomicUsize::new(0);
        crate::git::let_git_start();
        let mut read: Vec<(usize, FileRead)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        let mut parser = new_parser();
                        let mut out = Vec::new();
                        // Work-sharing: each worker takes the next file, so one folder of
                        // big files doesn't leave the other workers idle.
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&path) = mapped.get(i) else { break };
                            out.push((i, read_file(root, path, parser.as_mut())));
                        }
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect()
        });
        read.sort_unstable_by_key(|(i, _)| *i);
        let mut builder = CodeMapBuilder::new();
        for (_, file) in read {
            match file {
                FileRead::Parsed(parsed) => builder.add_parsed(parsed),
                FileRead::Generated => {}
                FileRead::Failed(path, message) => builder.problem(path, message),
            }
        }
        builder.finish()
    }

    /// Build the map from in-memory sources (path, text); handy for tests and for files
    /// with unsaved edits.
    pub fn from_sources<'a>(sources: impl IntoIterator<Item = (RepoPath, &'a str)>) -> Self {
        let mut builder = CodeMapBuilder::new();
        for (path, source) in sources {
            if Language::for_path(&path).is_some() && !is_generated(&path, source) {
                builder.add_file(path, source);
            }
        }
        builder.finish()
    }

    /// Every node in the map, depth first.
    pub fn nodes(&self) -> impl Iterator<Item = &MapNode> {
        self.roots.iter().flat_map(MapNode::descendants)
    }

    /// A copy of the map keeping only the top-level types (with everything inside them)
    /// for which `keep` holds, and the namespaces that still contain one. Namespace
    /// locations, files and problems narrow to the kept types' files; edges keep those
    /// whose `from` type is kept (what the kept code uses, wherever it lives). Ids stay
    /// the same, so facts keyed by id still apply. Used to show one component at Level 3.
    pub fn retain_types(&self, keep: impl Fn(&MapNode) -> bool) -> CodeMap {
        fn prune(node: &MapNode, keep: &dyn Fn(&MapNode) -> bool) -> Option<MapNode> {
            if !node.kind.is_namespace() {
                return keep(node).then(|| node.clone());
            }
            let children: Vec<MapNode> = node
                .children
                .iter()
                .filter_map(|c| prune(c, keep))
                .collect();
            if children.is_empty() {
                return None;
            }
            let files: BTreeSet<&RepoPath> = children
                .iter()
                .flat_map(MapNode::descendants)
                .flat_map(|n| n.locations.iter().map(|l| &l.path))
                .collect();
            let locations = node
                .locations
                .iter()
                .filter(|l| files.contains(&l.path))
                .cloned()
                .collect();
            Some(MapNode {
                id: node.id.clone(),
                kind: node.kind,
                name: node.name.clone(),
                locations,
                children,
            })
        }

        let roots: Vec<MapNode> = self.roots.iter().filter_map(|r| prune(r, &keep)).collect();
        let kept = CodeMap {
            roots,
            ..CodeMap::default()
        };
        let type_ids: BTreeSet<&str> = kept
            .nodes()
            .filter(|n| n.kind.is_type())
            .map(|n| n.id.as_str())
            .collect();
        let files: BTreeSet<&RepoPath> = kept
            .nodes()
            .flat_map(|n| n.locations.iter().map(|l| &l.path))
            .collect();
        let edges = self
            .edges
            .iter()
            .filter(|e| type_ids.contains(e.from.as_str()))
            .cloned()
            .collect();
        let file_list = self
            .files
            .iter()
            .filter(|f| files.contains(f))
            .cloned()
            .collect();
        let problems = self
            .problems
            .iter()
            .filter(|p| files.contains(&p.path))
            .cloned()
            .collect();
        CodeMap {
            edges,
            files: file_list,
            problems,
            ..kept
        }
    }

    /// The node with this id (the first, for overloaded members).
    pub fn node_by_id(&self, id: &str) -> Option<&MapNode> {
        self.nodes().find(|n| n.id == id)
    }

    /// Types matching `query`: an exact id, an id suffix after a dot
    /// (`Services.OrderService`), or a bare name with or without type parameters.
    pub fn find_types(&self, query: &str) -> Vec<&MapNode> {
        let exact: Vec<_> = self
            .nodes()
            .filter(|n| n.kind.is_type() && n.id == query)
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        let suffix = format!(".{query}");
        self.nodes()
            .filter(|n| n.kind.is_type())
            .filter(|n| n.id.ends_with(&suffix) || base_name(&n.name) == query)
            .collect()
    }

    /// Edges out of type `id`: what it uses.
    pub fn uses<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Edge> {
        self.edges.iter().filter(move |e| e.from == id)
    }

    /// Edges into type `id`: what uses it.
    pub fn used_by<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Edge> {
        self.edges.iter().filter(move |e| e.to == id)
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

    /// The path of the first type declared in `file`.
    pub fn first_type_in(&self, file: &RepoPath) -> Option<Vec<usize>> {
        fn search(nodes: &[MapNode], file: &RepoPath) -> Option<Vec<usize>> {
            nodes.iter().enumerate().find_map(|(i, node)| {
                if !node.locations.iter().any(|l| l.path == *file) {
                    return None;
                }
                if !node.kind.is_namespace() {
                    return Some(vec![i]);
                }
                let mut path = search(&node.children, file)?;
                path.insert(0, i);
                Some(path)
            })
        }
        search(&self.roots, file)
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

/// Whether a source file is generated code, which the map leaves out: nobody navigates
/// or designs it, it adds noise edges, and it can be most of the parse time (a real
/// solution had 261 EF Core migration `.Designer.cs` files, ~220 KB each: ~10 s of a
/// 15 s load). Follows Roslyn's convention: the file name, or an `<auto-generated`
/// marker in the leading comments.
pub fn is_generated(path: &RepoPath, source: &str) -> bool {
    is_generated_name(path) || has_generated_header(source)
}

/// `*.designer.cs`, `*.g.cs`, `*.g.i.cs`, `*.generated.cs` (case-insensitive), as Roslyn.
fn is_generated_name(path: &RepoPath) -> bool {
    let name = path
        .as_str()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    [".designer.cs", ".g.cs", ".g.i.cs", ".generated.cs"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// An `<auto-generated` marker in the file's leading comment block (Roslyn looks only at
/// the comments before the first token, so a mention further down doesn't count).
fn has_generated_header(source: &str) -> bool {
    source
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .take_while(|l| {
            l.is_empty() || l.starts_with("//") || l.starts_with("/*") || l.starts_with('*')
        })
        .any(|l| l.contains("<auto-generated"))
}

/// An identifier inside a type that may name another type, resolved in `finish`.
struct RawRef {
    /// Id of the type the mention is in.
    from: String,
    /// The identifier, e.g. `Order`.
    name: String,
    site: Location,
    /// Index into `CodeMapBuilder::usings` (the mentioning file's `using`s).
    file: usize,
}

/// One file read for the map, on a worker thread.
enum FileRead {
    Parsed(ParsedFile),
    /// Generated code (by its header), left out.
    Generated,
    Failed(RepoPath, String),
}

fn read_file(root: &Path, path: &RepoPath, parser: Option<&mut Parser>) -> FileRead {
    match std::fs::read_to_string(root.join(path.as_str())) {
        Ok(source) if has_generated_header(&source) => FileRead::Generated,
        Ok(source) => FileRead::Parsed(parse_file(parser, path.clone(), &source)),
        Err(err) => FileRead::Failed(path.clone(), format!("could not read: {err}")),
    }
}

/// A C# parser, or `None` if the grammar can't be loaded — which only happens when it was
/// generated for an incompatible tree-sitter ABI, which the dependency versions rule out;
/// it's reported per file rather than panicking.
fn new_parser() -> Option<Parser> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .is_ok()
        .then_some(parser)
}

/// One file's outline, owning everything (no borrow of the source), so files can be
/// parsed on worker threads and merged afterwards.
struct ParsedFile {
    path: RepoPath,
    /// `None` when no parser was available.
    outline: Option<Outline>,
    syntax_errors: bool,
}

/// What a file contributes to the map.
struct Outline {
    namespaces: Vec<(String, Location)>,
    types: Vec<(Option<String>, MapNode)>,
    usings: Vec<String>,
    global_usings: Vec<String>,
    refs: Vec<(String, String, Location)>,
}

/// Parse one file into its outline.
fn parse_file(parser: Option<&mut Parser>, path: RepoPath, source: &str) -> ParsedFile {
    let Some(tree) = parser.and_then(|p| p.parse(source, None)) else {
        return ParsedFile {
            path,
            outline: None,
            syntax_errors: false,
        };
    };
    let root = tree.root_node();
    let mut file = FileOutline {
        path: path.clone(),
        src: source.as_bytes(),
        namespaces: Vec::new(),
        types: Vec::new(),
        usings: Vec::new(),
        global_usings: Vec::new(),
        refs: Vec::new(),
    };
    file.walk_unit(root);
    ParsedFile {
        path,
        syntax_errors: root.has_error(),
        outline: Some(Outline {
            namespaces: file.namespaces,
            types: file.types,
            usings: file.usings,
            global_usings: file.global_usings,
            refs: file.refs,
        }),
    }
}

/// Accumulates parsed files into a [`CodeMap`].
struct CodeMapBuilder {
    /// Per file: the namespaces its `using` directives import.
    usings: Vec<Vec<String>>,
    /// `global using` namespaces, which apply to every file.
    global_usings: Vec<String>,
    refs: Vec<RawRef>,
    /// The parser for the sequential path, created on first use (`None` inside until
    /// then; `Some(None)` if the grammar couldn't load). Creating parsers is cheap but
    /// not free.
    parser: Option<Option<Parser>>,
    /// Namespace nodes keyed by full name (kept as a Vec: few namespaces, stable order).
    namespaces: Vec<MapNode>,
    /// Types declared outside any namespace.
    global: Vec<MapNode>,
    files: Vec<RepoPath>,
    problems: Vec<MapProblem>,
}

impl CodeMapBuilder {
    fn new() -> Self {
        Self {
            usings: Vec::new(),
            global_usings: Vec::new(),
            refs: Vec::new(),
            parser: None,
            namespaces: Vec::new(),
            global: Vec::new(),
            files: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn problem(&mut self, path: RepoPath, message: String) {
        self.problems.push(MapProblem { path, message });
    }

    /// Parse and add one file (the sequential path, for in-memory sources).
    fn add_file(&mut self, path: RepoPath, source: &str) {
        let parser = self.parser.get_or_insert_with(new_parser).as_mut();
        let parsed = parse_file(parser, path, source);
        self.add_parsed(parsed);
    }

    /// Merge one parsed file into the map. Files must arrive in a fixed order for the map
    /// to be deterministic.
    fn add_parsed(&mut self, parsed: ParsedFile) {
        let path = parsed.path;
        self.files.push(path.clone());
        let Some(mut file) = parsed.outline else {
            self.problem(path, "the C# parser is unavailable".into());
            return;
        };
        if parsed.syntax_errors {
            self.problem(path, "syntax errors; mapped partly".into());
        }
        let file_index = self.usings.len();
        self.usings.push(file.usings);
        self.global_usings.append(&mut file.global_usings);
        self.refs
            .extend(file.refs.into_iter().map(|(from, name, site)| RawRef {
                from,
                name,
                site,
                file: file_index,
            }));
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
        for node in &mut roots {
            assign_ids(node, None);
        }
        let edges = resolve_edges(&roots, &self.refs, &self.usings, &self.global_usings);
        self.files.sort();
        CodeMap {
            roots,
            edges,
            files: self.files,
            problems: self.problems,
        }
    }
}

/// Set `id` on `node` and its descendants. Namespace names are already full; types
/// and members are qualified by their parent's id.
fn assign_ids(node: &mut MapNode, parent: Option<&str>) {
    node.id = match (node.kind.is_namespace(), parent) {
        (true, _) | (false, None) => node.name.clone(),
        (false, Some(parent)) => format!("{parent}.{}", node.name),
    };
    let id = node.id.clone();
    for child in &mut node.children {
        assign_ids(child, Some(&id));
    }
}

/// A type's name without type parameters: `IRepository<T>` → `IRepository`.
fn base_name(name: &str) -> &str {
    name.split('<').next().unwrap_or(name)
}

/// The scope a type id is declared in: its namespace or enclosing type
/// (`Shop.Orders.Order.Line` → `Shop.Orders.Order`), or `""` at the top level.
fn scope_of(id: &str) -> &str {
    id.rsplit_once('.').map_or("", |(scope, _)| scope)
}

/// Resolve raw identifier mentions into type-to-type edges (ADR 0016).
fn resolve_edges(
    roots: &[MapNode],
    refs: &[RawRef],
    usings: &[Vec<String>],
    global_usings: &[String],
) -> Vec<Edge> {
    // Type ids by base name: the candidates an identifier could mean.
    let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
    for node in roots.iter().flat_map(MapNode::descendants) {
        if node.kind.is_type() {
            by_name
                .entry(base_name(&node.name))
                .or_default()
                .push(&node.id);
        }
    }
    let global: HashSet<&str> = global_usings.iter().map(String::as_str).collect();

    let mut edges: HashMap<(&str, &str), Edge> = HashMap::new();
    for raw in refs {
        let Some(candidates) = by_name.get(raw.name.as_str()) else {
            continue;
        };
        let Some(to) = resolve(&raw.from, candidates, &usings[raw.file], &global) else {
            continue;
        };
        // A type mentioning itself, its nested types or its enclosing type is
        // containment, not a dependency.
        if to == raw.from
            || raw.from.starts_with(&format!("{to}."))
            || to.starts_with(&format!("{}.", raw.from))
        {
            continue;
        }
        let edge = edges
            .entry((raw.from.as_str(), to))
            .or_insert_with(|| Edge {
                from: raw.from.clone(),
                to: to.to_owned(),
                count: 0,
                sites: Vec::new(),
            });
        edge.count += 1;
        if edge.sites.len() < MAX_EDGE_SITES {
            edge.sites.push(raw.site.clone());
        }
    }
    let mut edges: Vec<Edge> = edges.into_values().collect();
    edges.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
    edges
}

/// Which candidate type a name used inside type `from` means, following C#'s lookup
/// order closely enough: the innermost enclosing scope that declares it, then the
/// file's (and global) `using` namespaces. `None` when not visible or ambiguous.
///
/// There is deliberately no "unique name anywhere in the repo" fallback: on
/// eShopOnWeb it turned `List<T>` into a Blazor page class named `List` and method
/// calls like `SetQuantities` into test classes of that name. C# doesn't see a type
/// that isn't in scope or imported, so neither do we.
fn resolve<'a>(
    from: &str,
    candidates: &[&'a str],
    usings: &[String],
    global: &HashSet<&str>,
) -> Option<&'a str> {
    // Enclosing scopes, innermost first: `A.B.C` → `A.B.C`, `A.B`, `A`.
    let mut scope = Some(from);
    while let Some(s) = scope {
        let found: Vec<_> = candidates.iter().filter(|c| scope_of(c) == s).collect();
        if let [only] = found.as_slice() {
            return Some(only);
        }
        scope = s.rsplit_once('.').map(|(outer, _)| outer);
    }
    let imported: Vec<_> = candidates
        .iter()
        .filter(|c| {
            let scope = scope_of(c);
            usings.iter().any(|u| u == scope) || global.contains(scope)
        })
        .collect();
    match imported.as_slice() {
        [only] => Some(only),
        _ => None,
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
    /// Namespaces imported by `using` directives anywhere in the file.
    usings: Vec<String>,
    /// Namespaces imported by `global using`.
    global_usings: Vec<String>,
    /// (type id, identifier, site) for each capitalised identifier inside a type.
    refs: Vec<(String, String, Location)>,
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

    /// Record a `using` directive's namespace. Aliases (`using X = Y;`) and
    /// `using static` are skipped: they don't import a namespace's types by name.
    fn record_using(&mut self, node: Node) {
        if node.child_by_field_name("name").is_some() {
            return;
        }
        let mut cursor = node.walk();
        let mut is_global = false;
        let mut target = None;
        for child in node.children(&mut cursor) {
            match child.kind() {
                "global" => is_global = true,
                "static" => return,
                "identifier" | "qualified_name" if target.is_none() => {
                    target = Some(self.text(child).split_whitespace().collect::<String>());
                }
                _ => {}
            }
        }
        if let Some(target) = target {
            if is_global {
                self.global_usings.push(target);
            } else {
                self.usings.push(target);
            }
        }
    }

    /// A declaration at namespace level (or inside an error-recovery node).
    fn walk_declaration(&mut self, node: Node, namespace: Option<&str>) {
        match node.kind() {
            "using_directive" => self.record_using(node),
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
                if let Some(ty) = self.type_node(node, namespace) {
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
    /// a type declaration. `scope` is the enclosing namespace or type id, used to
    /// record which type each identifier mention belongs to.
    fn type_node(&mut self, node: Node, scope: Option<&str>) -> Option<MapNode> {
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
        let id = match scope {
            Some(scope) => format!("{scope}.{name}"),
            None => name.clone(),
        };
        self.collect_refs(node, &id);
        let mut ty = MapNode::new(kind, name, self.location(node));
        if let Some(body) = node.child_by_field_name("body") {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match self.type_node(child, Some(&id)) {
                    Some(nested) => ty.children.push(nested),
                    None => ty.children.extend(self.members(child)),
                }
            }
        }
        Some(ty)
    }

    /// Record every capitalised identifier inside type declaration `node` (its base
    /// list, signatures and bodies) as a possible type mention, skipping nested type
    /// declarations, which record their own.
    fn collect_refs(&mut self, node: Node, id: &str) {
        // Children are pushed in reverse so the stack pops them in source order.
        let mut stack = Vec::new();
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
        while let Some(current) = stack.pop() {
            if is_type_declaration(current.kind()) {
                continue;
            }
            if current.kind() == "identifier" {
                if is_name_position(current) {
                    continue;
                }
                let text = current.utf8_text(self.src).unwrap_or_default();
                // C# type names are PascalCase; this cheaply drops locals and keywords.
                if text.starts_with(|c: char| c.is_ascii_uppercase()) {
                    let site = Location {
                        path: self.path.clone(),
                        lines: LineRange::line(current.start_position().row as u32 + 1)
                            .unwrap_or(LineRange { start: 1, end: 1 }),
                    };
                    self.refs.push((id.to_owned(), text.to_owned(), site));
                }
                continue;
            }
            let mut cursor = current.walk();
            let children: Vec<_> = current.named_children(&mut cursor).collect();
            stack.extend(children.into_iter().rev());
        }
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

/// Whether an identifier is a *name* rather than a type mention: a declaration's own
/// name (`void Submit()`, `int Total`), or the member after a dot (`basket.Items`).
/// A qualified type name (`Entities.Order`) keeps its last part, which is the type.
fn is_name_position(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    parent.kind() != "qualified_name" && parent.child_by_field_name("name") == Some(node)
}

fn is_type_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "struct_declaration"
            | "interface_declaration"
            | "record_declaration"
            | "enum_declaration"
            | "delegate_declaration"
    )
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
    fn generated_code_is_left_out() {
        let ef = "// <auto-generated />\nusing System;\nnamespace Db.Migrations { partial class Init {} }\n";
        let map = map(&[
            ("src/Order.cs", "namespace Shop { class Order {} }"),
            (
                "src/Migrations/1_Init.Designer.cs",
                "namespace Db { class ByName {} }",
            ),
            ("src/Migrations/1_Init.cs", ef),
            ("obj/Thing.g.cs", "namespace Gen { class G {} }"),
            // A mention below the first token doesn't make a file generated.
            (
                "src/Note.cs",
                "namespace Shop {\n// see <auto-generated> docs\nclass Note {} }",
            ),
        ]);
        let names: Vec<&str> = map.nodes().map(|n| n.name.as_str()).collect();
        assert!(
            names.contains(&"Order") && names.contains(&"Note"),
            "{names:?}"
        );
        for generated in ["ByName", "Init", "G"] {
            assert!(
                !names.contains(&generated),
                "{generated} is generated: {names:?}"
            );
        }
        assert!(is_generated(&p("A/B.DESIGNER.CS"), ""));
        assert!(!is_generated(&p("A/Designer.cs"), "class X {}"));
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

    const SHOP: &str = "\
namespace Shop.Orders
{
    public enum Status { Open }
    public interface IRepo<T> { T Find(); }
    public class Order
    {
        public Line[] Lines;
        public class Line { public Order Parent; }
    }
    public class OrderService
    {
        private readonly IRepo<Order> repo;
        public OrderService(IRepo<Order> repo) { this.repo = repo; }
        public Order Get() => new Order();
    }
}
";

    fn edge<'a>(map: &'a CodeMap, from: &str, to: &str) -> Option<&'a Edge> {
        map.edges.iter().find(|e| e.from == from && e.to == to)
    }

    #[test]
    fn ids_are_qualified() {
        let map = map(&[("a.cs", SHOP)]);
        let ids: Vec<_> = map.nodes().map(|n| n.id.as_str()).collect();
        assert!(ids.contains(&"Shop.Orders"));
        assert!(ids.contains(&"Shop.Orders.IRepo<T>"));
        assert!(ids.contains(&"Shop.Orders.Order.Line"));
        assert!(ids.contains(&"Shop.Orders.OrderService.Get"));
    }

    #[test]
    fn edges_count_mentions_and_skip_containment() {
        let map = map(&[("a.cs", SHOP)]);
        let uses = edge(&map, "Shop.Orders.OrderService", "Shop.Orders.Order").unwrap();
        // IRepo<Order> twice, the return type, and `new Order()`.
        assert_eq!(uses.count, 4);
        assert_eq!(uses.sites[0].lines, LineRange::line(12).unwrap());
        let repo = edge(&map, "Shop.Orders.OrderService", "Shop.Orders.IRepo<T>").unwrap();
        assert_eq!(repo.count, 2);
        // A nested type and its parent contain each other; that's not a dependency.
        assert!(edge(&map, "Shop.Orders.Order", "Shop.Orders.Order.Line").is_none());
        assert!(edge(&map, "Shop.Orders.Order.Line", "Shop.Orders.Order").is_none());
        // Nobody mentions Status.
        assert_eq!(map.used_by("Shop.Orders.Status").count(), 0);
        assert_eq!(map.uses("Shop.Orders.OrderService").count(), 2);
    }

    #[test]
    fn names_resolve_by_scope_then_usings_then_uniqueness() {
        let map = map(&[
            ("a.cs", SHOP),
            (
                "b.cs",
                "namespace Shop.Billing { public enum Status { Due } class Invoice { Status s; } }\n",
            ),
            (
                "c.cs",
                "using Shop.Orders;\nnamespace Shop.Reporting { class Report { Status s; decimal Sum(Order o) => 0; } }\n",
            ),
            (
                "d.cs",
                "namespace Other { class X { Status s; OrderService svc; } }\n",
            ),
        ]);
        // Same namespace wins.
        assert!(edge(&map, "Shop.Billing.Invoice", "Shop.Billing.Status").is_some());
        // A `using` picks between two `Status` types.
        assert!(edge(&map, "Shop.Reporting.Report", "Shop.Orders.Status").is_some());
        assert!(edge(&map, "Shop.Reporting.Report", "Shop.Billing.Status").is_none());
        assert!(edge(&map, "Shop.Reporting.Report", "Shop.Orders.Order").is_some());
        // Neither in scope nor imported: no edge, even for a repo-wide unique name.
        assert_eq!(map.uses("Other.X").count(), 0);
    }

    #[test]
    fn member_names_are_not_type_mentions() {
        let map = map(&[
            ("a.cs", SHOP),
            (
                "t.cs",
                "using Shop.Orders;\nnamespace Tests { class Get { } class T { void Run(OrderService s) { s.Get(); } } }\n",
            ),
        ]);
        // `s.Get()` calls a method; it isn't the test class `Get`.
        assert!(edge(&map, "Tests.T", "Tests.Get").is_none());
        assert!(edge(&map, "Tests.T", "Shop.Orders.OrderService").is_some());
    }

    #[test]
    fn global_usings_apply_to_every_file() {
        let map = map(&[
            ("a.cs", SHOP),
            (
                "b.cs",
                "namespace Shop.Billing { public enum Status { Due } }\n",
            ),
            ("g.cs", "global using Shop.Billing;\n"),
            ("c.cs", "namespace Other { class X { Status s; } }\n"),
        ]);
        assert!(edge(&map, "Other.X", "Shop.Billing.Status").is_some());
    }

    #[test]
    fn find_types_by_id_suffix_or_name() {
        let map = map(&[("a.cs", SHOP)]);
        let ids =
            |q: &str| -> Vec<String> { map.find_types(q).iter().map(|n| n.id.clone()).collect() };
        assert_eq!(ids("Shop.Orders.Order"), vec!["Shop.Orders.Order"]);
        assert_eq!(ids("Orders.OrderService"), vec!["Shop.Orders.OrderService"]);
        assert_eq!(ids("IRepo"), vec!["Shop.Orders.IRepo<T>"]);
        assert_eq!(ids("Line"), vec!["Shop.Orders.Order.Line"]);
        assert!(ids("Nope").is_empty());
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

    #[test]
    fn the_first_type_in_a_file() {
        let map = map(&[
            ("a.cs", "namespace Shop { class A {} }"),
            (
                "b.cs",
                "namespace Shop { class B { void M() {} } class C {} }",
            ),
        ]);
        let path = map.first_type_in(&p("b.cs")).unwrap();
        assert_eq!(map.node(&path).unwrap().id, "Shop.B");
        assert_eq!(map.first_type_in(&p("gone.cs")), None);
    }

    #[test]
    fn retain_types_keeps_matching_types_and_their_namespaces() {
        let map = CodeMap::from_sources([
            (
                p("core/Order.cs"),
                "namespace Shop { public class Order { class Line {} } }",
            ),
            (
                p("web/Page.cs"),
                "namespace Shop { public class Page { Order o; } }",
            ),
            (
                p("web/Other.cs"),
                "using Shop; namespace Web { public class Home { Page p; } }",
            ),
        ]);
        let web = map.retain_types(|t| t.locations[0].path.as_str().starts_with("web/"));
        let ids: Vec<_> = web.nodes().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "Shop",
                "Shop.Page",
                "Shop.Page.o",
                "Web",
                "Web.Home",
                "Web.Home.p"
            ]
        );
        // The merged namespace narrows to the kept file.
        let shop = web.node_by_id("Shop").unwrap();
        assert_eq!(shop.locations.len(), 1);
        assert_eq!(shop.locations[0].path.as_str(), "web/Page.cs");
        assert_eq!(web.files.len(), 2);
        // Edges out of kept types stay, even to types outside the subset.
        let edges: Vec<_> = web
            .edges
            .iter()
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        assert_eq!(
            edges,
            vec![("Shop.Page", "Shop.Order"), ("Web.Home", "Shop.Page")]
        );
        // Nothing kept: an empty map.
        assert!(map.retain_types(|_| false).roots.is_empty());
    }
}
