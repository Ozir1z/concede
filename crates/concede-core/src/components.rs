//! Architecture-level **components** (VISION Level 1, ADR 0019).
//!
//! A component is one .NET project (`.csproj`). This module builds, from the repository's
//! project files and the type-level [`CodeMap`] (ADR 0013, 0016):
//! - one [`Component`] per project file, with its declared `<ProjectReference>`s;
//! - each type assigned to the component whose directory is the longest path-prefix of the
//!   type's file (so a nested project wins over its parent);
//! - [`ComponentEdge`]s: the roll-up of type-to-type edges between components, each marked
//!   [`Declared`](DepStatus::Declared), [`Transitive`](DepStatus::Transitive),
//!   [`Undeclared`](DepStatus::Undeclared) or [`DeclaredUnused`](DepStatus::DeclaredUnused)
//!   — declared-but-unused and used-but-undeclared are both architecture signals.
//!
//! The component id is the project file's repo path: unique and stable, so overlays and
//! extensions can key facts to it (ADR 0017). Parsing `.csproj` does file I/O; building is
//! synchronous — call it off the UI thread, like the map.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use crate::change_store::ChangeStore;
use crate::code_map::CodeMap;
use crate::error::Result;
use crate::model::RepoPath;

/// One .NET project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Component {
    /// Stable id: the project file's repo path (e.g. `src/Core/Core.csproj`).
    pub id: String,
    /// Display name: the project file's stem (e.g. `Core`).
    pub name: String,
    /// The project directory, repo-relative (`""` for a project at the repo root).
    pub dir: String,
    /// The project file.
    pub project_file: RepoPath,
    /// Ids of the components this project declares a `<ProjectReference>` to, sorted.
    /// References that don't resolve to a known project are dropped.
    pub declared_refs: Vec<String>,
    /// How many types the map assigns to this component.
    pub type_count: u32,
    /// A test project: it references the test SDK (`Microsoft.NET.Test.Sdk`) or
    /// is built with `MSTest.Sdk`, sets `<IsTestProject>true`, or lives under a `test`/`tests` directory (shared test
    /// helpers). The architecture level groups these out of the way.
    pub is_test: bool,
    /// A program rather than a library: a web, worker, Blazor WebAssembly or Azure Functions
    /// project, or one with an executable `<OutputType>`.
    pub is_runnable: bool,
}

/// Whether a dependency is declared, used, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DepStatus {
    /// Declared as a `<ProjectReference>` and actually used.
    Declared,
    /// Used, not declared directly, but reachable through declared references (MSBuild
    /// flows `ProjectReference`s transitively, so the compiler allows it).
    Transitive,
    /// Types reference across the components but no `<ProjectReference>` declares it.
    Undeclared,
    /// A `<ProjectReference>` with no actual type usage.
    DeclaredUnused,
}

/// A component-to-component dependency: `from` depends on `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ComponentEdge {
    pub from: String,
    pub to: String,
    /// Rolled-up count of type mentions across the components (0 when declared but unused).
    pub count: u32,
    pub status: DepStatus,
    /// Already implied by a longer chain of declared references (`A → B → C` implies
    /// `A → C`). Always true for [`Transitive`](DepStatus::Transitive); for declared edges
    /// it marks the redundant ones an overview can leave out.
    pub implied: bool,
}

/// The architecture of a repository: its components and the dependencies between them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ComponentMap {
    /// Components, sorted by id.
    pub components: Vec<Component>,
    /// Dependencies, sorted by (`from`, `to`).
    pub edges: Vec<ComponentEdge>,
    /// Types that fall under no project directory.
    pub ungrouped_types: u32,
}

/// A project file parsed into the inputs [`ComponentMap::assemble`] needs, before it is
/// matched against the map. Kept separate so the roll-up logic is tested without disk I/O.
#[derive(Debug, Clone)]
struct RawProject {
    file: RepoPath,
    /// Raw `Include` values of `<ProjectReference>` elements, as written.
    ref_includes: Vec<String>,
    /// References the test SDK or declares itself a test project.
    test_marker: bool,
    runnable: bool,
}

impl ComponentMap {
    /// Read the repository's project files and roll the map's type edges up into
    /// component dependencies. Does file I/O (reads each `.csproj`); keep it off the UI
    /// thread.
    pub fn build(vcs: &impl ChangeStore, map: &CodeMap) -> Result<Self> {
        let files = vcs.files()?;
        Ok(Self::from_disk(vcs.root(), &files, map))
    }

    /// Build from `files` under `root`, reading the `.csproj` files among them. Project
    /// files that can't be read are skipped.
    pub fn from_disk(root: &Path, files: &[RepoPath], map: &CodeMap) -> Self {
        let projects = files
            .iter()
            .filter(|p| is_project_file(p))
            .filter_map(|p| {
                let source = std::fs::read_to_string(root.join(p.as_str())).ok()?;
                Some(RawProject::parse(p.clone(), &source))
            })
            .collect();
        Self::assemble(projects, map)
    }

    /// Build from in-memory project files (path, contents) and a map; for tests.
    pub fn from_sources<'a>(
        projects: impl IntoIterator<Item = (RepoPath, &'a str)>,
        map: &CodeMap,
    ) -> Self {
        let projects = projects
            .into_iter()
            .map(|(file, source)| RawProject::parse(file, source))
            .collect();
        Self::assemble(projects, map)
    }

    /// The component with this id.
    pub fn component(&self, id: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.id == id)
    }

    /// Edges out of component `id`: what it depends on.
    pub fn depends_on<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a ComponentEdge> {
        self.edges.iter().filter(move |e| e.from == id)
    }

    /// Edges into component `id`: what depends on it.
    pub fn dependents<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a ComponentEdge> {
        self.edges.iter().filter(move |e| e.to == id)
    }

    /// The component that owns the file at `path`: the one whose directory is the longest
    /// path-prefix of it (the same rule types are assigned by).
    pub fn owner_of(&self, path: &str) -> Option<&Component> {
        self.components
            .iter()
            .filter(|c| dir_contains(&c.dir, path))
            .max_by_key(|c| c.dir.len())
    }

    /// The part of `map` that belongs to component `id`: its types, in their namespaces
    /// (Level 3 for one component). Empty if the id is unknown.
    pub fn structure_of(&self, id: &str, map: &CodeMap) -> CodeMap {
        map.retain_types(|t| {
            t.locations
                .first()
                .and_then(|l| self.owner_of(l.path.as_str()))
                .is_some_and(|c| c.id == id)
        })
    }

    /// The core roll-up: match parsed projects against the map's types and edges.
    fn assemble(projects: Vec<RawProject>, map: &CodeMap) -> Self {
        // Build the component list first; the id is the project-file path.
        let mut components: Vec<Component> = projects
            .iter()
            .map(|p| Component {
                id: p.file.as_str().to_owned(),
                name: project_name(&p.file),
                dir: project_dir(&p.file).to_owned(),
                project_file: p.file.clone(),
                declared_refs: Vec::new(),
                type_count: 0,
                is_test: p.test_marker || in_test_dir(&p.file),
                is_runnable: p.runnable,
            })
            .collect();
        components.sort_by(|a, b| a.id.cmp(&b.id));

        // Resolve each project's `<ProjectReference>` includes to component ids. `known` is
        // owned so it doesn't hold a borrow across the `iter_mut` below.
        let known: std::collections::HashSet<String> =
            components.iter().map(|c| c.id.clone()).collect();
        for project in &projects {
            let dir = project_dir(&project.file);
            let mut refs: Vec<String> = project
                .ref_includes
                .iter()
                .filter_map(|inc| resolve_ref(dir, inc))
                .filter(|id| known.contains(id))
                .collect();
            refs.sort();
            refs.dedup();
            if let Some(c) = components
                .iter_mut()
                .find(|c| c.id == project.file.as_str())
            {
                c.declared_refs = refs;
            }
        }

        // Assign every type to a component by longest directory prefix, counting types.
        // `dirs` is sorted longest-first so the first prefix match is the most specific.
        let mut dirs: Vec<(String, String)> = components
            .iter()
            .map(|c| (c.dir.clone(), c.id.clone()))
            .collect();
        dirs.sort_by_key(|(dir, _)| std::cmp::Reverse(dir.len()));

        let mut type_component: BTreeMap<&str, String> = BTreeMap::new();
        let mut ungrouped_types = 0u32;
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        for node in map.nodes().filter(|n| n.kind.is_type()) {
            let Some(file) = node.locations.first().map(|l| l.path.as_str()) else {
                continue;
            };
            match dirs.iter().find(|(dir, _)| dir_contains(dir, file)) {
                Some((_, id)) => {
                    type_component.insert(node.id.as_str(), id.clone());
                    *counts.entry(id.clone()).or_default() += 1;
                }
                None => ungrouped_types += 1,
            }
        }
        for c in &mut components {
            c.type_count = counts.get(&c.id).copied().unwrap_or(0);
        }

        // Roll type edges up into used (from, to) component pairs.
        let mut used: BTreeMap<(String, String), u32> = BTreeMap::new();
        for edge in &map.edges {
            let (Some(from), Some(to)) = (
                type_component.get(edge.from.as_str()),
                type_component.get(edge.to.as_str()),
            ) else {
                continue;
            };
            if from != to {
                *used.entry((from.clone(), to.clone())).or_default() += edge.count;
            }
        }

        // Merge used pairs with declared references into one edge set.
        let mut edges: BTreeMap<(String, String), ComponentEdge> = BTreeMap::new();
        for ((from, to), count) in used {
            let declared = components
                .iter()
                .find(|c| c.id == from)
                .is_some_and(|c| c.declared_refs.contains(&to));
            let status = if declared {
                DepStatus::Declared
            } else if reaches(&components, &from, &to, None) {
                DepStatus::Transitive
            } else {
                DepStatus::Undeclared
            };
            let implied = match status {
                DepStatus::Declared => reaches(&components, &from, &to, Some(&to)),
                DepStatus::Transitive => true,
                _ => false,
            };
            edges.insert(
                (from.clone(), to.clone()),
                ComponentEdge {
                    from,
                    to,
                    count,
                    status,
                    implied,
                },
            );
        }
        for c in &components {
            for to in &c.declared_refs {
                edges
                    .entry((c.id.clone(), to.clone()))
                    .or_insert_with(|| ComponentEdge {
                        from: c.id.clone(),
                        to: to.clone(),
                        count: 0,
                        status: DepStatus::DeclaredUnused,
                        implied: reaches(&components, &c.id, to, Some(to)),
                    });
            }
        }
        let edges = edges.into_values().collect();

        ComponentMap {
            components,
            edges,
            ungrouped_types,
        }
    }
}

/// Whether `to` is reachable from `from` through declared references (a depth-first walk;
/// `seen` guards against reference cycles). `skip_direct` ignores `from`'s own direct
/// reference to that id, to ask whether a direct reference is also implied by a chain.
fn reaches(components: &[Component], from: &str, to: &str, skip_direct: Option<&str>) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![from];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(c) = components.iter().find(|c| c.id == id) else {
            continue;
        };
        for r in &c.declared_refs {
            if id == from && skip_direct == Some(r.as_str()) {
                continue;
            }
            if r == to {
                return true;
            }
            stack.push(r.as_str());
        }
    }
    false
}

impl RawProject {
    fn parse(file: RepoPath, source: &str) -> Self {
        let parsed = parse_project(source);
        Self {
            file,
            ref_includes: parsed.refs,
            test_marker: parsed.test_marker,
            runnable: parsed.runnable,
        }
    }
}

/// Whether a project file sits under a directory named `test` or `tests` (any case).
fn in_test_dir(file: &RepoPath) -> bool {
    let dir = project_dir(file);
    dir.split('/')
        .any(|seg| seg.eq_ignore_ascii_case("test") || seg.eq_ignore_ascii_case("tests"))
}

/// Whether `path` is a .NET project file.
fn is_project_file(path: &RepoPath) -> bool {
    path.as_str()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("csproj"))
}

/// A project file's directory, repo-relative (`""` at the repo root).
fn project_dir(file: &RepoPath) -> &str {
    file.as_str().rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// A project file's display name: its stem (`src/Core/Core.csproj` → `Core`).
fn project_name(file: &RepoPath) -> String {
    let base = file
        .as_str()
        .rsplit_once('/')
        .map_or(file.as_str(), |(_, b)| b);
    base.strip_suffix(".csproj")
        .or_else(|| base.rsplit_once('.').map(|(stem, _)| stem))
        .unwrap_or(base)
        .to_owned()
}

/// Whether directory `dir` contains `file` (a path-segment prefix). `""` contains
/// everything, so a root-level project is the fallback owner.
fn dir_contains(dir: &str, file: &str) -> bool {
    dir.is_empty()
        || file
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Resolve a `<ProjectReference Include="…">` value against the project's directory into a
/// repo-relative path (the referenced component's id). Backslashes are normalised and
/// `.`/`..` segments are applied; `None` if it escapes the repository root.
fn resolve_ref(project_dir: &str, include: &str) -> Option<String> {
    // `normalized` outlives the borrows in `parts`, so the segments can be `&str`.
    let normalized = include.replace('\\', "/");
    let mut parts: Vec<&str> = if project_dir.is_empty() {
        Vec::new()
    } else {
        project_dir.split('/').collect()
    };
    for seg in normalized.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// Extract the `Include` values of every `<ProjectReference>` element in a `.csproj`.
pub fn parse_project_refs(source: &str) -> Vec<String> {
    parse_project(source).refs
}

/// What we read from a `.csproj`.
struct ParsedProject {
    refs: Vec<String>,
    /// A `Microsoft.NET.Test.Sdk` package reference or `<IsTestProject>true`.
    test_marker: bool,
    /// See [`Component::is_runnable`].
    runnable: bool,
}

/// Read a `.csproj` with quick-xml, so commented-out elements and attribute order don't
/// trip it up.
fn parse_project(source: &str) -> ParsedProject {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(source);
    reader.config_mut().trim_text(true);
    let mut refs = Vec::new();
    let mut test_marker = false;
    let mut in_is_test = false;
    let mut in_output_type = false;
    let mut runnable_sdk = false;
    // What `<OutputType>` says, which beats what the SDK implies.
    let mut executable = None;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                let name = e.local_name();
                let name = name.into_inner();
                in_is_test = local_eq(name, b"IsTestProject");
                in_output_type = local_eq(name, b"OutputType");
                runnable_sdk |= local_eq(name, b"AzureFunctionsVersion");
                let is_ref = local_eq(name, b"ProjectReference");
                let is_pkg = local_eq(name, b"PackageReference");
                if local_eq(name, b"Project") {
                    // `<Project Sdk="MSTest.Sdk/3.6.4">`: the SDK brings the test packages.
                    for attr in e.attributes().flatten() {
                        if !local_eq(attr.key.local_name().into_inner(), b"Sdk") {
                            continue;
                        }
                        if let Ok(sdk) = quick_xml::escape::unescape(&attr.value) {
                            test_marker |= has_sdk(&sdk, &["MSTest.Sdk"]);
                            runnable_sdk |= has_sdk(&sdk, RUNNABLE_SDKS);
                        }
                    }
                }
                if !is_ref && !is_pkg {
                    buf.clear();
                    continue;
                }
                for attr in e.attributes().flatten() {
                    if !local_eq(attr.key.local_name().into_inner(), b"Include") {
                        continue;
                    }
                    let Ok(value) = quick_xml::escape::unescape(&attr.value) else {
                        continue;
                    };
                    if is_ref {
                        refs.push(value.into_owned());
                    } else if value.eq_ignore_ascii_case("Microsoft.NET.Test.Sdk") {
                        test_marker = true;
                    }
                }
            }
            Ok(Event::Text(t)) if in_is_test => {
                if t.as_ref().trim_ascii().eq_ignore_ascii_case("true") {
                    test_marker = true;
                }
            }
            Ok(Event::Text(t)) if in_output_type => {
                let kind = t.as_ref().trim_ascii();
                executable =
                    Some(kind.eq_ignore_ascii_case("exe") || kind.eq_ignore_ascii_case("winexe"));
            }
            Ok(Event::End(_)) => {
                in_is_test = false;
                in_output_type = false;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    ParsedProject {
        refs,
        test_marker,
        runnable: executable.unwrap_or(runnable_sdk),
    }
}

/// SDKs whose projects are programs unless they say otherwise.
const RUNNABLE_SDKS: &[&str] = &[
    "Microsoft.NET.Sdk.Web",
    "Microsoft.NET.Sdk.Worker",
    "Microsoft.NET.Sdk.BlazorWebAssembly",
];

/// Whether an `Sdk` attribute (`Name/version`, `;`-separated) names one of `wanted`.
fn has_sdk(sdk: &str, wanted: &[&str]) -> bool {
    sdk.split(';')
        .filter_map(|s| s.split('/').next())
        .any(|name| wanted.iter().any(|w| name.trim().eq_ignore_ascii_case(w)))
}

/// Local-name equality against a byte-string literal, regardless of whether quick-xml
/// hands back `&str` or `&[u8]`.
fn local_eq(name: impl AsRef<[u8]>, want: &[u8]) -> bool {
    name.as_ref() == want
}

/// For each edge, whether it is redundant: its target is also reachable from its source
/// through other edges (`a → b → c` makes `a → c` redundant). Dropping the redundant ones
/// leaves the transitive reduction, the skeleton an overview draws. Edges in a cycle are
/// handled conservatively: an edge counts as redundant only if a path that avoids it
/// exists. Deterministic; fine for the small graphs drawn here (O(E·(V+E))).
pub fn redundant_edges(edges: &[(String, String)]) -> Vec<bool> {
    edges
        .iter()
        .enumerate()
        .map(|(skip, (from, to))| {
            if from == to {
                return false;
            }
            let mut seen = std::collections::BTreeSet::new();
            let mut stack = vec![from.as_str()];
            while let Some(at) = stack.pop() {
                if !seen.insert(at) {
                    continue;
                }
                for (i, (f, t)) in edges.iter().enumerate() {
                    if i == skip || f != at {
                        continue;
                    }
                    if t == to {
                        return true;
                    }
                    stack.push(t.as_str());
                }
            }
            false
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redundant_edges_are_the_ones_a_longer_path_covers() {
        let edges: Vec<(String, String)> = [("a", "b"), ("b", "c"), ("a", "c"), ("c", "a")]
            .iter()
            .map(|(f, t)| (f.to_string(), t.to_string()))
            .collect();
        // a → c is covered by a → b → c; the cycle edge c → a is covered by nothing else.
        assert_eq!(redundant_edges(&edges), vec![false, false, true, false]);
    }

    fn p(path: &str) -> RepoPath {
        RepoPath::new(path).unwrap()
    }

    #[test]
    fn parses_project_references() {
        let csproj = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <ProjectReference Include="..\Core\Core.csproj" />
    <!-- <ProjectReference Include="..\Dead\Dead.csproj" /> -->
    <PackageReference Include="Serilog" Version="3.0.0" />
    <ProjectReference Include="../Shared/Shared.csproj"></ProjectReference>
  </ItemGroup>
</Project>
"#;
        assert_eq!(
            parse_project_refs(csproj),
            vec!["..\\Core\\Core.csproj", "../Shared/Shared.csproj"]
        );
    }

    #[test]
    fn resolves_references_relative_to_the_project_dir() {
        assert_eq!(
            resolve_ref("src/Web", "..\\Core\\Core.csproj").as_deref(),
            Some("src/Core/Core.csproj")
        );
        assert_eq!(
            resolve_ref("src/Web", "../../lib/Util/Util.csproj").as_deref(),
            Some("lib/Util/Util.csproj")
        );
        assert_eq!(
            resolve_ref("App", "./App.csproj").as_deref(),
            Some("App/App.csproj")
        );
        // Escapes the repo root.
        assert_eq!(resolve_ref("", "../Outside.csproj"), None);
    }

    /// Clean-architecture shape: Web → Infrastructure → Core, Web → Core.
    const CORE: &str = "\
namespace Shop.Core {
  public interface IRepo<T> { T Get(); }
  public class Order { public int Id; }
}
";
    const INFRA: &str = "\
using Shop.Core;
namespace Shop.Infra {
  public class SqlRepo : IRepo<Order> { public Order Get() => new Order(); }
}
";
    const WEB: &str = "\
using Shop.Core;
using Shop.Infra;
namespace Shop.Web {
  public class OrdersController { SqlRepo repo; Order o; }
}
";

    fn eshop_like() -> ComponentMap {
        let map = CodeMap::from_sources([
            (p("src/Core/Order.cs"), CORE),
            (p("src/Infra/SqlRepo.cs"), INFRA),
            (p("src/Web/OrdersController.cs"), WEB),
        ]);
        ComponentMap::from_sources(
            [
                (p("src/Core/Core.csproj"), "<Project></Project>"),
                (
                    p("src/Infra/Infra.csproj"),
                    r#"<Project><ItemGroup><ProjectReference Include="..\Core\Core.csproj"/></ItemGroup></Project>"#,
                ),
                (
                    p("src/Web/Web.csproj"),
                    r#"<Project><ItemGroup>
                        <ProjectReference Include="..\Core\Core.csproj"/>
                        <ProjectReference Include="..\Infra\Infra.csproj"/>
                    </ItemGroup></Project>"#,
                ),
            ],
            &map,
        )
    }

    #[test]
    fn components_carry_name_dir_and_type_count() {
        let arch = eshop_like();
        let names: Vec<_> = arch.components.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["Core", "Infra", "Web"]);
        let core = arch.component("src/Core/Core.csproj").unwrap();
        assert_eq!(core.dir, "src/Core");
        assert_eq!(core.type_count, 2); // IRepo<T>, Order
        assert_eq!(arch.ungrouped_types, 0);
    }

    #[test]
    fn edges_roll_up_type_usage_and_match_declarations() {
        let arch = eshop_like();
        let edge = |from: &str, to: &str| {
            arch.edges
                .iter()
                .find(|e| e.from.contains(from) && e.to.contains(to))
                .cloned()
        };
        // Web uses both Core and Infra, both declared.
        assert_eq!(edge("Web", "Core").unwrap().status, DepStatus::Declared);
        assert_eq!(edge("Web", "Infra").unwrap().status, DepStatus::Declared);
        // Infra uses Core, declared.
        assert_eq!(edge("Infra", "Core").unwrap().status, DepStatus::Declared);
        // Core depends on nobody.
        assert_eq!(arch.depends_on("src/Core/Core.csproj").count(), 0);
        assert_eq!(arch.dependents("src/Core/Core.csproj").count(), 2);
    }

    #[test]
    fn flags_undeclared_and_declared_unused() {
        let map = CodeMap::from_sources([
            (p("src/Core/Order.cs"), CORE),
            (p("src/Web/OrdersController.cs"), WEB),
        ]);
        // Web uses Core and Infra in code, but declares only Util (which nothing uses) and
        // has no Infra project at all, so Infra usage is dropped (unknown component).
        let arch = ComponentMap::from_sources(
            [
                (p("src/Core/Core.csproj"), "<Project></Project>"),
                (p("src/Util/Util.csproj"), "<Project></Project>"),
                (
                    p("src/Web/Web.csproj"),
                    r#"<Project><ItemGroup>
                        <ProjectReference Include="..\Util\Util.csproj"/>
                    </ItemGroup></Project>"#,
                ),
            ],
            &map,
        );
        let edge = |from: &str, to: &str| {
            arch.edges
                .iter()
                .find(|e| e.from.contains(from) && e.to.contains(to))
                .cloned()
        };
        // Web uses Core but never declared it: used-but-undeclared.
        assert_eq!(edge("Web", "Core").unwrap().status, DepStatus::Undeclared);
        // Web declared Util but never uses it: declared-but-unused, count 0.
        let util = edge("Web", "Util").unwrap();
        assert_eq!(util.status, DepStatus::DeclaredUnused);
        assert_eq!(util.count, 0);
    }

    #[test]
    fn a_declared_edge_covered_by_a_chain_is_implied() {
        // Web → Core is declared, but Web → Infra → Core already implies it.
        let arch = eshop_like();
        let implied = |from: &str, to: &str| {
            arch.edges
                .iter()
                .find(|e| e.from.contains(from) && e.to.contains(to))
                .map(|e| e.implied)
        };
        assert_eq!(implied("Web", "Core"), Some(true));
        assert_eq!(implied("Web", "Infra"), Some(false));
        assert_eq!(implied("Infra", "Core"), Some(false));
    }

    #[test]
    fn test_projects_are_recognised_by_sdk_flag_or_directory() {
        let map = CodeMap::default();
        let arch = ComponentMap::from_sources(
            [
                (p("src/App/App.csproj"), "<Project></Project>"),
                (
                    p("src/App.Specs/App.Specs.csproj"),
                    r#"<Project><ItemGroup><PackageReference Include="Microsoft.NET.Test.Sdk" Version="17" /></ItemGroup></Project>"#,
                ),
                (
                    p("src/Checks/Checks.csproj"),
                    "<Project><PropertyGroup><IsTestProject> true </IsTestProject></PropertyGroup></Project>",
                ),
                (
                    p("src/Off/Off.csproj"),
                    "<Project><PropertyGroup><IsTestProject>false</IsTestProject></PropertyGroup></Project>",
                ),
                (p("Tests/Helpers/Helpers.csproj"), "<Project></Project>"),
                (
                    p("src/Units/Units.csproj"),
                    "\u{feff}<Project Sdk=\"MSTest.Sdk/3.6.4\"></Project>",
                ),
                (
                    p("src/Site/Site.csproj"),
                    r#"<Project Sdk="Microsoft.NET.Sdk.Web"></Project>"#,
                ),
            ],
            &map,
        );
        let is_test = |name: &str| {
            arch.components
                .iter()
                .find(|c| c.name == name)
                .unwrap()
                .is_test
        };
        assert!(!is_test("App"));
        assert!(is_test("App.Specs"));
        assert!(is_test("Checks"));
        assert!(!is_test("Off"));
        assert!(is_test("Helpers"));
        assert!(is_test("Units"));
        assert!(!is_test("Site"));
    }

    #[test]
    fn runnable_projects_are_recognised_by_sdk_or_output_type() {
        let runnable = |source: &str| parse_project(source).runnable;
        assert!(runnable(
            r#"<Project Sdk="Microsoft.NET.Sdk.Web"></Project>"#
        ));
        assert!(runnable(
            r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType></PropertyGroup></Project>"#
        ));
        assert!(runnable(
            r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><AzureFunctionsVersion>v4</AzureFunctionsVersion></PropertyGroup></Project>"#
        ));
        assert!(!runnable(r#"<Project Sdk="Microsoft.NET.Sdk"></Project>"#));
        // A web SDK library.
        assert!(!runnable(
            r#"<Project Sdk="Microsoft.NET.Sdk.Web"><PropertyGroup><OutputType>Library</OutputType></PropertyGroup></Project>"#
        ));
    }

    #[test]
    fn usage_through_a_declared_chain_is_transitive_not_undeclared() {
        // Web uses Core but declares only Infra, which declares Core: MSBuild allows it.
        let map = CodeMap::from_sources([
            (p("src/Core/Order.cs"), CORE),
            (p("src/Infra/SqlRepo.cs"), INFRA),
            (p("src/Web/OrdersController.cs"), WEB),
        ]);
        let arch = ComponentMap::from_sources(
            [
                (
                    p("src/Core/Core.csproj"),
                    // A cycle back to Web must not hang the reachability walk.
                    r#"<Project><ItemGroup><ProjectReference Include="..\Web\Web.csproj"/></ItemGroup></Project>"#,
                ),
                (
                    p("src/Infra/Infra.csproj"),
                    r#"<Project><ItemGroup><ProjectReference Include="..\Core\Core.csproj"/></ItemGroup></Project>"#,
                ),
                (
                    p("src/Web/Web.csproj"),
                    r#"<Project><ItemGroup><ProjectReference Include="..\Infra\Infra.csproj"/></ItemGroup></Project>"#,
                ),
            ],
            &map,
        );
        let status = |from: &str, to: &str| {
            arch.edges
                .iter()
                .find(|e| e.from.contains(from) && e.to.contains(to))
                .map(|e| e.status)
        };
        assert_eq!(status("Web", "Infra"), Some(DepStatus::Declared));
        assert_eq!(status("Web", "Core"), Some(DepStatus::Transitive));
    }

    #[test]
    fn nested_projects_win_over_their_parent() {
        let map = CodeMap::from_sources([
            (p("src/Outer/A.cs"), "namespace O { class A {} }"),
            (p("src/Outer/Inner/B.cs"), "namespace I { class B {} }"),
        ]);
        let arch = ComponentMap::from_sources(
            [
                (p("src/Outer/Outer.csproj"), "<Project></Project>"),
                (p("src/Outer/Inner/Inner.csproj"), "<Project></Project>"),
            ],
            &map,
        );
        assert_eq!(
            arch.component("src/Outer/Outer.csproj").unwrap().type_count,
            1
        );
        assert_eq!(
            arch.component("src/Outer/Inner/Inner.csproj")
                .unwrap()
                .type_count,
            1
        );
    }

    #[test]
    fn types_outside_any_project_are_ungrouped() {
        let map = CodeMap::from_sources([(p("loose/X.cs"), "namespace N { class X {} }")]);
        let arch =
            ComponentMap::from_sources([(p("src/Core/Core.csproj"), "<Project></Project>")], &map);
        assert_eq!(arch.ungrouped_types, 1);
        assert_eq!(
            arch.component("src/Core/Core.csproj").unwrap().type_count,
            0
        );
    }

    #[test]
    fn structure_of_a_component_holds_only_its_types() {
        let map = CodeMap::from_sources([
            (p("src/Outer/A.cs"), "namespace O { class A {} }"),
            (p("src/Outer/Inner/B.cs"), "namespace I { class B {} }"),
        ]);
        let arch = ComponentMap::from_sources(
            [
                (p("src/Outer/Outer.csproj"), "<Project></Project>"),
                (p("src/Outer/Inner/Inner.csproj"), "<Project></Project>"),
            ],
            &map,
        );
        assert_eq!(arch.owner_of("src/Outer/Inner/B.cs").unwrap().name, "Inner");
        assert_eq!(arch.owner_of("src/Outer/A.cs").unwrap().name, "Outer");
        assert!(arch.owner_of("elsewhere/C.cs").is_none());
        let outer = arch.structure_of("src/Outer/Outer.csproj", &map);
        let ids: Vec<_> = outer.nodes().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, vec!["O", "O.A"]);
        assert!(arch.structure_of("nope", &map).roots.is_empty());
    }
}
