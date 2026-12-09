//! The **solution tree**: the repository's files as groups → projects → folders → files,
//! for the panel beside the code (ADR 0025).
//!
//! The nodes sit in one flat list, parents before their children, so a subtree is a range
//! of it. Skipping a folded node is a jump to its `end`, and a node's index identifies it
//! for as long as the tree lives.

use std::collections::{BTreeMap, BTreeSet};

use crate::components::ComponentMap;
use crate::groups::GroupRule;
use crate::model::RepoPath;

const OTHER: &str = "Other files";

/// What a tree node stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeKind {
    /// A group of projects, or the files outside any project.
    Group,
    /// A project, by component id.
    Project(String),
    Folder,
    File(RepoPath),
}

/// One node of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub name: String,
    pub kind: TreeKind,
    pub depth: usize,
    pub parent: Option<usize>,
    /// One past the last node inside this one.
    pub end: usize,
    /// Unfolded before the user touches anything.
    starts_open: bool,
}

/// How a node changed; a folder takes the strongest mark inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TreeMark {
    /// Committed on the branch.
    Branch,
    Uncommitted,
}

/// The solution tree. See the module docs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileTree {
    pub nodes: Vec<TreeNode>,
}

/// Folders and files of one directory while the tree is built.
#[derive(Default)]
struct Dir<'a> {
    folders: BTreeMap<&'a str, Dir<'a>>,
    files: BTreeMap<&'a str, &'a RepoPath>,
}

impl<'a> Dir<'a> {
    fn add(&mut self, inside: &'a str, path: &'a RepoPath) {
        match inside.split_once('/') {
            Some((folder, rest)) => self.folders.entry(folder).or_default().add(rest, path),
            None => {
                self.files.insert(inside, path);
            }
        }
    }
}

impl FileTree {
    /// Arrange `files`: the groups of the map with their projects, each file under the
    /// project that owns it, then the files outside any project. Without projects the
    /// folders are the top level.
    pub fn build(files: &[RepoPath], components: &ComponentMap) -> Self {
        let mut by_project: BTreeMap<&str, Dir> = BTreeMap::new();
        let mut other = Dir::default();
        for path in files {
            let full = path.as_str();
            match components.owner_of(full) {
                Some(c) => {
                    let inside = full.strip_prefix(c.dir.as_str()).unwrap_or(full);
                    by_project
                        .entry(&c.id)
                        .or_default()
                        .add(inside.trim_start_matches('/'), path);
                }
                None => other.add(full, path),
            }
        }

        let mut tree = Self::default();
        if components.components.is_empty() {
            tree.add_dir(&other, None);
            return tree;
        }
        let groups = components.groups();
        let names = components.short_names(&groups);
        for group in &groups {
            let open = group.rule != GroupRule::Tests;
            let at = tree.open(&group.name, TreeKind::Group, None, open);
            for id in &group.members {
                let name = names.get(id).unwrap_or(id);
                let project = tree.open(name, TreeKind::Project(id.clone()), Some(at), false);
                if let Some(dir) = by_project.get(id.as_str()) {
                    tree.add_dir(dir, Some(project));
                }
                tree.close(project);
            }
            tree.close(at);
        }
        if !other.files.is_empty() || !other.folders.is_empty() {
            let at = tree.open(OTHER, TreeKind::Group, None, false);
            tree.add_dir(&other, Some(at));
            tree.close(at);
        }
        tree
    }

    /// Folders first, then files, both ignoring case.
    fn add_dir(&mut self, dir: &Dir, parent: Option<usize>) {
        let mut folders: Vec<_> = dir.folders.iter().collect();
        folders.sort_by_key(|(name, _)| name.to_lowercase());
        for (name, inner) in folders {
            let at = self.open(name, TreeKind::Folder, parent, false);
            self.add_dir(inner, Some(at));
            self.close(at);
        }
        let mut files: Vec<_> = dir.files.iter().collect();
        files.sort_by_key(|(name, _)| name.to_lowercase());
        for (name, path) in files {
            let at = self.open(name, TreeKind::File((*path).clone()), parent, false);
            self.close(at);
        }
    }

    fn open(&mut self, name: &str, kind: TreeKind, parent: Option<usize>, open: bool) -> usize {
        self.nodes.push(TreeNode {
            name: name.to_owned(),
            kind,
            depth: parent.map_or(0, |p| self.nodes[p].depth + 1),
            parent,
            end: 0,
            starts_open: open,
        });
        self.nodes.len() - 1
    }

    fn close(&mut self, at: usize) {
        self.nodes[at].end = self.nodes.len();
    }

    /// The nodes to unfold at first: the groups, so the projects show.
    pub fn starts_open(&self) -> BTreeSet<usize> {
        (0..self.nodes.len())
            .filter(|&i| self.nodes[i].starts_open)
            .collect()
    }

    /// The nodes showing, top to bottom, when only those in `open` are unfolded.
    pub fn visible(&self, open: &BTreeSet<usize>) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < self.nodes.len() {
            out.push(at);
            at = if open.contains(&at) {
                at + 1
            } else {
                self.nodes[at].end
            };
        }
        out
    }

    /// The node of the file `path`.
    pub fn find(&self, path: &RepoPath) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| matches!(&n.kind, TreeKind::File(p) if p == path))
    }

    /// The node of the project with this component id.
    pub fn find_project(&self, id: &str) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| matches!(&n.kind, TreeKind::Project(p) if p == id))
    }

    /// A name for every node that survives a re-read of the tree: the names from the top
    /// down to it, joined by `/` (node indices shift as soon as a file is added). Parents
    /// come before their children, so one pass builds them all.
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let key = match node.parent {
                Some(parent) => format!("{}/{}", keys[parent], node.name),
                None => node.name.clone(),
            };
            keys.push(key);
        }
        keys
    }

    /// The nodes around `at`, innermost first.
    pub fn ancestors(&self, at: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.nodes[at].parent, |&p| self.nodes[p].parent)
    }

    /// Whether there is anything inside `at` to unfold.
    pub fn has_children(&self, at: usize) -> bool {
        self.nodes[at].end > at + 1
    }

    /// Each node's mark, given the changed files.
    pub fn marks(&self, changed: &BTreeMap<&RepoPath, TreeMark>) -> Vec<Option<TreeMark>> {
        let mut marks: Vec<Option<TreeMark>> = self
            .nodes
            .iter()
            .map(|n| match &n.kind {
                TreeKind::File(path) => changed.get(path).copied(),
                _ => None,
            })
            .collect();
        // Children come after their parent, so going backwards carries marks all the way up.
        for at in (0..marks.len()).rev() {
            if let Some(parent) = self.nodes[at].parent {
                marks[parent] = marks[parent].max(marks[at]);
            }
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::CodeMap;

    fn p(path: &str) -> RepoPath {
        RepoPath::new(path).unwrap()
    }

    fn build(paths: &[&str]) -> FileTree {
        let files: Vec<RepoPath> = paths.iter().map(|s| p(s)).collect();
        let projects = files
            .iter()
            .filter(|f| f.as_str().ends_with(".csproj"))
            .map(|f| (f.clone(), "<Project></Project>"));
        let components = ComponentMap::from_sources(projects, &CodeMap::default());
        FileTree::build(&files, &components)
    }

    fn show(tree: &FileTree, visible: &[usize]) -> Vec<String> {
        visible
            .iter()
            .map(|&i| {
                let n = &tree.nodes[i];
                format!("{}{}", "  ".repeat(n.depth), n.name)
            })
            .collect()
    }

    #[test]
    fn keys_name_nodes_by_their_path_and_survive_a_new_file() {
        let before = build(&["src/Web/Web.csproj", "src/Web/Order.cs"]);
        let after = build(&[
            "src/Web/Web.csproj",
            "src/Web/Basket.cs",
            "src/Web/Order.cs",
        ]);
        let order = |tree: &FileTree| tree.find(&p("src/Web/Order.cs")).unwrap();
        let (old_keys, new_keys) = (before.keys(), after.keys());
        assert_eq!(old_keys.len(), before.nodes.len());
        assert_ne!(order(&before), order(&after), "the index moved");
        assert_eq!(old_keys[order(&before)], new_keys[order(&after)]);
        assert!(old_keys[order(&before)].ends_with("/Order.cs"));
        let unique: BTreeSet<&String> = new_keys.iter().collect();
        assert_eq!(unique.len(), new_keys.len());
    }

    fn all(tree: &FileTree) -> BTreeSet<usize> {
        (0..tree.nodes.len()).collect()
    }

    const REPO: &[&str] = &[
        "README.md",
        "Web/Web.csproj",
        "Web/program.cs",
        "Web/Api/Zeta.cs",
        "Web/api2/a.cs",
        "Web/App.cs",
        "tests/Units/Units.csproj",
        "docs/a/b.md",
    ];

    #[test]
    fn groups_then_projects_then_folders_then_files() {
        let tree = build(REPO);
        assert_eq!(
            show(&tree, &tree.visible(&all(&tree))),
            [
                "Apps",
                "  Web",
                "    Api",
                "      Zeta.cs",
                "    api2",
                "      a.cs",
                "    App.cs",
                "    program.cs",
                "    Web.csproj",
                "Tests",
                "  Units",
                "    Units.csproj",
                "Other files",
                "  docs",
                "    a",
                "      b.md",
                "  README.md",
            ]
        );
    }

    #[test]
    fn starts_with_the_projects_showing_and_the_tests_folded() {
        let tree = build(REPO);
        assert_eq!(
            show(&tree, &tree.visible(&tree.starts_open())),
            ["Apps", "  Web", "Tests", "Other files"]
        );
    }

    #[test]
    fn a_project_inside_another_owns_its_own_files() {
        let tree = build(&["Out/Out.csproj", "Out/In/In.csproj", "Out/In/a.cs"]);
        let file = tree.find(&p("Out/In/a.cs")).unwrap();
        let project = tree.nodes[file].parent.unwrap();
        assert_eq!(
            tree.nodes[project].kind,
            TreeKind::Project("Out/In/In.csproj".into())
        );
    }

    #[test]
    fn a_project_at_the_root_owns_the_root_files() {
        let tree = build(&["App.csproj", "src/a.cs"]);
        assert_eq!(
            show(&tree, &tree.visible(&all(&tree))),
            ["Apps", "  App", "    src", "      a.cs", "    App.csproj"]
        );
    }

    #[test]
    fn without_projects_the_folders_are_the_top() {
        let tree = build(&["src/a.rs", "b.rs"]);
        assert_eq!(
            show(&tree, &tree.visible(&all(&tree))),
            ["src", "  a.rs", "b.rs"]
        );
        assert_eq!(tree.visible(&BTreeSet::new()).len(), 2);
    }

    #[test]
    fn a_folded_node_carries_the_strongest_mark_inside() {
        let tree = build(REPO);
        let (committed, live, readme) = (p("Web/App.cs"), p("Web/Api/Zeta.cs"), p("README.md"));
        let changed = BTreeMap::from([
            (&committed, TreeMark::Branch),
            (&live, TreeMark::Uncommitted),
            (&readme, TreeMark::Branch),
        ]);
        let marks = tree.marks(&changed);
        let of = |name: &str| marks[tree.nodes.iter().position(|n| n.name == name).unwrap()];
        assert_eq!(of("Api"), Some(TreeMark::Uncommitted));
        assert_eq!(of("Apps"), Some(TreeMark::Uncommitted));
        assert_eq!(of("App.cs"), Some(TreeMark::Branch));
        assert_eq!(of("Other files"), Some(TreeMark::Branch));
        assert_eq!(of("docs"), None);
        assert_eq!(of("Tests"), None);
    }

    #[test]
    fn ancestors_lead_to_the_top() {
        let tree = build(REPO);
        let file = tree.find(&p("Web/Api/Zeta.cs")).unwrap();
        let names: Vec<_> = tree
            .ancestors(file)
            .map(|i| tree.nodes[i].name.as_str())
            .collect();
        assert_eq!(names, ["Api", "Web", "Apps"]);
        assert!(!tree.has_children(file));
        assert!(tree.find(&p("gone.cs")).is_none());
        assert_eq!(tree.find_project("Web/Web.csproj"), Some(1));
        assert_eq!(tree.find_project("gone.csproj"), None);
    }
}
