//! The Code Map view (Phase 4, ADR 0014): the repository's structure drawn as nested
//! regions — namespaces containing type cards containing member rows — laid out by
//! flexbox, so positions are deterministic and the layout costs us no geometry code.
//!
//! The map is built from `concede_core::CodeMap` on a background task (see
//! `ConcedeRoot::start_map_load`); this module only renders it and moves the
//! selection, which is a path of child indices (`CodeMap::step` does the moving).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use concede_core::{
    BranchDiffs, ChangeBase, CodeMap, Concede, FileTree, Heat, MapNode, MapStep, NodeKind,
    RepoPath, TreeMark,
};
use gpui::{AnyElement, Context, ScrollHandle, canvas, div, point, prelude::*, px, rgb};

use crate::arch_view::ArchModel;
use crate::{
    ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, ROW_SELECTED, TEXT,
    centered_message, vertical_scrollbar,
};

/// Where the map is in its lifecycle: read in the background, then shown.
pub(crate) enum MapState {
    Loading,
    /// Boxed: the loaded model is large, and this keeps the enum small.
    Ready(Box<Loaded>),
    Failed(String),
}

/// Everything the map shows, read once in the background.
pub(crate) struct Loaded {
    /// The whole repository's structure (Level 3).
    pub(crate) code: CodeMap,
    /// Components, their layout and per-component structure (Level 1). `None` when the
    /// repository has no project files.
    pub(crate) arch: Option<ArchModel>,
    /// The solution tree beside the code, and how each of its nodes changed (empty until
    /// the change set has been read).
    pub(crate) tree: FileTree,
    pub(crate) tree_marks: Vec<Option<TreeMark>>,
    /// The branch's change heat, projected onto components. `None` until the change set
    /// has been read (it arrives after the map; see [`load_changes`]).
    pub(crate) heat: Option<ChangeHeat>,
}

/// Change heat ready for the view: per component id, in two layers (ADR 0021, 0022).
/// Computed once on the background task from [`Concede::branch_change_set`]; the view only
/// looks values up. The **live** layer is the uncommitted work in progress and draws loud;
/// the rest of the branch draws quiet behind it. It goes direct rather than through the
/// [`concede_core::Facts`] seam because the tint needs the reviewed/unreviewed split that a
/// plain fact value would flatten; the `ChangeFacts` provider remains the seam for
/// extensions and live presence (ADR 0017).
#[derive(Debug, Clone, Default)]
pub(crate) struct ChangeHeat {
    /// Heat by component id: everything versus the base (branch commits + uncommitted).
    components: BTreeMap<String, Heat>,
    /// Heat by component id: uncommitted only.
    live: BTreeMap<String, Heat>,
    /// Heat by map node id (Level 3), both layers like the components'.
    nodes: BTreeMap<String, Heat>,
    live_nodes: BTreeMap<String, Heat>,
    /// Changed lines across everything / the uncommitted layer, and the components the
    /// uncommitted layer touches, for the bar.
    pub(crate) total_lines: u32,
    pub(crate) live_lines: u32,
    pub(crate) live_components: usize,
    /// What the change set is measured against (`None` if git couldn't say).
    pub(crate) base: Option<ChangeBase>,
    /// Both layers' hunks, so Level 4 opens a file without git.
    pub(crate) diffs: Option<Arc<BranchDiffs>>,
    /// Every changed file, for the Changes list: grouped by component (in name order,
    /// files outside any component last), then by path.
    pub(crate) files: Vec<ChangedFile>,
}

/// One changed file in the Changes list.
#[derive(Debug, Clone)]
pub(crate) struct ChangedFile {
    pub(crate) path: RepoPath,
    /// Changed lines versus the base (new side; a pure deletion counts the two lines
    /// around it).
    pub(crate) lines: u32,
    /// Of those, uncommitted (0 when the file's change is all committed).
    pub(crate) live_lines: u32,
    /// The owning component's name, if any.
    pub(crate) component: Option<String>,
}

/// Which layers of the change set the map shows (`u` toggles).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ChangeLayer {
    /// Uncommitted work loud, the branch's commits quiet behind it.
    #[default]
    All,
    /// Only the uncommitted work.
    Uncommitted,
}

impl ChangeHeat {
    /// The components whose heat is different in `self` than in `before` and still there:
    /// where new change just landed (a rewrite of changed lines counts, a revert to clean
    /// doesn't). They pulse once (`live`).
    pub(crate) fn stirred(&self, before: &ChangeHeat) -> Vec<String> {
        let mut ids: Vec<String> = [
            (&self.live, &before.live),
            (&self.components, &before.components),
        ]
        .into_iter()
        .flat_map(|(now, then)| {
            now.iter()
                .filter(move |(id, heat)| then.get(*id) != Some(heat))
                .map(|(id, _)| id.clone())
        })
        .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// A component's heat as drawn under `layer`: `(heat, loud)`. Loud is uncommitted work;
    /// quiet is change the branch already committed. `None` when it shows no change.
    pub(crate) fn component(&self, id: &str, layer: ChangeLayer) -> Option<(Heat, bool)> {
        if let Some(live) = self.live.get(id) {
            return Some((*live, true));
        }
        match layer {
            ChangeLayer::All => self.components.get(id).map(|h| (*h, false)),
            ChangeLayer::Uncommitted => None,
        }
    }

    /// A map node's heat as drawn under `layer`, like [`ChangeHeat::component`].
    pub(crate) fn node(&self, id: &str, layer: ChangeLayer) -> Option<(Heat, bool)> {
        if let Some(live) = self.live_nodes.get(id) {
            return Some((*live, true));
        }
        match layer {
            ChangeLayer::All => self.nodes.get(id).map(|h| (*h, false)),
            ChangeLayer::Uncommitted => None,
        }
    }

    /// Whether the change set has a committed layer at all (on a feature branch). On the
    /// default branch everything is uncommitted and the toggle has nothing to hide.
    pub(crate) fn layered(&self) -> bool {
        matches!(self.base, Some(ChangeBase::Branch(_)))
    }

    /// "since main": what the branch numbers are relative to, for labels.
    pub(crate) fn base_label(&self) -> String {
        match &self.base {
            Some(ChangeBase::Branch(b)) => {
                let base = b.base_name.strip_prefix("origin/").unwrap_or(&b.base_name);
                match &b.branch {
                    Some(branch) => format!("{branch} · since {base}"),
                    None => format!("since {base}"),
                }
            }
            _ => "uncommitted".to_owned(),
        }
    }

    /// The branch name alone, if on a feature branch.
    pub(crate) fn branch_name(&self) -> Option<&str> {
        match &self.base {
            Some(ChangeBase::Branch(b)) => b.branch.as_deref(),
            _ => None,
        }
    }
}

/// Build the map for the repository containing `root`: the sources are parsed once,
/// then rolled up into components and laid out. Blocking (file I/O, parsing, layout):
/// run it on the background executor, never on the UI thread.
pub(crate) fn load_map(root: &Path) -> MapState {
    let concede = match Concede::open(root) {
        Ok(concede) => concede,
        Err(error) => return MapState::Failed(format!("Couldn't open the repository: {error}")),
    };
    let (code, components, tree) = match concede.code_and_components() {
        Ok(read) => read,
        Err(error) => {
            return MapState::Failed(format!("Couldn't read the code structure: {error}"));
        }
    };
    let arch = ArchModel::build(&code, components);
    MapState::Ready(Box::new(Loaded {
        code,
        arch,
        tree,
        tree_marks: Vec::new(),
        heat: None,
    }))
}

/// Read the branch's change set (ADR 0022). Separate from [`load_map`] so the map never
/// waits on git: it's a handful of git calls, and on Windows each costs 100-200 ms just
/// to start a process. Blocking: run on the background executor. `None` when git fails —
/// that just means no heat.
/// The change set: since the branch left the default branch, or since `since` (an agent
/// run's start, ADR 0028).
pub(crate) fn load_changes(
    root: &Path,
    since: Option<concede_core::BranchBase>,
) -> Option<concede_core::BranchChanges> {
    let concede = Concede::open(root).ok()?;
    match since {
        Some(base) => concede.change_set_since(base),
        None => concede.branch_change_set(),
    }
    .ok()
}

/// Lines per file in a change set.
fn lines_by_file(changes: &concede_core::ChangeSet) -> BTreeMap<RepoPath, u32> {
    let mut by_file: BTreeMap<RepoPath, u32> = BTreeMap::new();
    for span in &changes.spans {
        *by_file.entry(span.path.clone()).or_default() += span.lines.end - span.lines.start + 1;
    }
    by_file
}

/// Roll a branch's change set up for the view: both layers' component and node heat,
/// totals and the Changes list. Cheap (a pass over the changed spans, and one over the
/// nodes looking up their own files' spans), so it runs on the UI thread when the change
/// set arrives; `CONCEDE_FRAME_TRACE` logs how long it took.
pub(crate) fn change_heat(
    branch: concede_core::BranchChanges,
    components: Option<&concede_core::ComponentMap>,
    code: &concede_core::CodeMap,
) -> ChangeHeat {
    let started = std::time::Instant::now();
    let nodes = branch.changes.node_heat(code);
    let live_nodes = branch.uncommitted.node_heat(code);
    if std::env::var_os("CONCEDE_FRAME_TRACE").is_some() {
        eprintln!("concede: node heat in {:.1?}", started.elapsed());
    }
    let heat_of = |set: &concede_core::ChangeSet| {
        components
            .map(|c| set.component_heat(c))
            .unwrap_or_default()
    };
    let components_heat = heat_of(&branch.changes);
    let live = heat_of(&branch.uncommitted);
    let live_by_file = lines_by_file(&branch.uncommitted);
    let mut files: Vec<ChangedFile> = lines_by_file(&branch.changes)
        .into_iter()
        .map(|(path, lines)| ChangedFile {
            component: components
                .and_then(|c| c.owner_of(path.as_str()))
                .map(|c| c.name.clone()),
            live_lines: live_by_file.get(&path).copied().unwrap_or(0),
            path,
            lines,
        })
        .collect();
    // `None` sorts first for Option; put files outside any component last instead.
    files.sort_by(|a, b| {
        (a.component.is_none(), &a.component, &a.path).cmp(&(
            b.component.is_none(),
            &b.component,
            &b.path,
        ))
    });
    ChangeHeat {
        components: components_heat,
        nodes,
        live_nodes,
        live_components: live.len(),
        live,
        total_lines: files.iter().map(|f| f.lines).sum(),
        live_lines: live_by_file.values().sum(),
        base: Some(branch.base),
        diffs: Some(branch.diffs),
        files,
    }
}

/// Cards with more members than this collapse, unless the selection is inside them.
const COLLAPSE_OVER: usize = 12;
/// How many members a collapsed card still shows.
const COLLAPSED_SHOW: usize = 8;
const CARD_WIDTH: f32 = 290.0;
/// Above this many nodes in total, namespaces without the selection draw their types
/// as compact chips (semantic zoom), keeping a big map's frame inside the budget. A
/// full card costs ~10 elements per member; a chip costs ~3 in all.
const DETAIL_BUDGET: usize = 600;
/// Above this many nodes in one namespace, even the selected one draws its types as chips
/// and opens only the selected type.
const SECTION_BUDGET: usize = 250;
const ROW_HEIGHT: f32 = 22.0;

// Kind colours: types get distinct hues so a region's make-up reads at a glance;
// members stay quieter.
const NAMESPACE_BG: u32 = 0x222227;
const SECTION_ACTIVE: u32 = 0x3d4766;
const CARD_ACTIVE: u32 = 0x4a5578;
const SIZE_BAR: u32 = 0x45454e;

fn kind_color(kind: NodeKind) -> u32 {
    match kind {
        NodeKind::Namespace => ACCENT,
        NodeKind::Class => 0x8ab4ff,
        NodeKind::Interface => 0x6fd3b8,
        NodeKind::Struct => 0xc3a6ff,
        NodeKind::Record => 0xe8c46a,
        NodeKind::Enum => 0xf0a070,
        NodeKind::Delegate => 0xb0b0b8,
        NodeKind::Method | NodeKind::Constructor | NodeKind::Destructor | NodeKind::Operator => {
            0xd8c887
        }
        NodeKind::Property | NodeKind::Indexer => 0x9cc6e8,
        NodeKind::Field | NodeKind::EnumMember => 0xa8a8b0,
        NodeKind::Event => 0xe0a0c8,
    }
}

/// A one- or two-character badge for a node kind.
fn kind_glyph(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Namespace => "N",
        NodeKind::Class => "C",
        NodeKind::Interface => "I",
        NodeKind::Struct => "S",
        NodeKind::Record => "R",
        NodeKind::Enum => "E",
        NodeKind::Delegate => "D",
        NodeKind::Method => "m",
        NodeKind::Constructor => "new",
        NodeKind::Destructor => "~",
        NodeKind::Operator => "op",
        NodeKind::Property => "p",
        NodeKind::Indexer => "[]",
        NodeKind::Field => "f",
        NodeKind::EnumMember => "·",
        NodeKind::Event => "e",
    }
}

/// Total declared lines over all of a node's locations.
fn node_lines(node: &MapNode) -> u32 {
    node.locations
        .iter()
        .map(|l| l.lines.end - l.lines.start + 1)
        .sum()
}

/// Width of a member's size bar: grows with its line count, sub-linearly so a
/// 200-line method doesn't drown out everything else.
fn size_bar_width(lines: u32) -> f32 {
    ((lines as f32).sqrt() * 7.0).min(56.0)
}

/// `path:lines` for a node's first location, plus how many more it has.
pub(crate) fn location_label(node: &MapNode) -> String {
    match node.locations.as_slice() {
        [] => String::new(),
        [only] => format!("{}:{}", only.path, only.lines),
        [first, rest @ ..] => format!("{}:{}  (+{} more)", first.path, first.lines, rest.len()),
    }
}

/// A namespace's types and their members.
fn node_count(namespace: &MapNode) -> usize {
    namespace
        .children
        .iter()
        .map(|t| 1 + t.children.len())
        .sum()
}

/// Whether `inner` is `outer` or inside it.
fn is_within(inner: &[usize], outer: &[usize]) -> bool {
    inner.starts_with(outer)
}

/// Per-render bookkeeping: hands out unique element ids, and knows the selection.
struct Painter<'a> {
    selected: &'a [usize],
    /// Whether namespaces away from the selection are drawn compactly.
    compact: bool,
    next_id: usize,
    scroll: &'a ScrollHandle,
    reveal: &'a Rc<Cell<bool>>,
}

impl Painter<'_> {
    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    /// An invisible element filling the selected node that, right after layout,
    /// scrolls the map so the node is in view — but only once per selection change
    /// (`reveal`), so it never fights the user's own scrolling.
    fn reveal_marker(&self) -> AnyElement {
        let handle = self.scroll.clone();
        let reveal = self.reveal.clone();
        canvas(
            move |bounds, window, _cx| {
                // The viewport is measured by a previous layout; until it has been (e.g.
                // the first frame after zooming in), keep the request for the next frame.
                let viewport = handle.bounds();
                if !reveal.get() || f32::from(viewport.size.height) <= 0.0 {
                    return;
                }
                reveal.set(false);
                let view_top = f32::from(viewport.origin.y);
                let view_bottom = view_top + f32::from(viewport.size.height);
                let top = f32::from(bounds.origin.y);
                let bottom = top + f32::from(bounds.size.height);
                const MARGIN: f32 = 24.0;
                let delta = if top < view_top + MARGIN {
                    top - (view_top + MARGIN)
                } else if bottom > view_bottom - MARGIN {
                    // Scroll down, but never so far that the top leaves the view.
                    (bottom - (view_bottom - MARGIN)).min(top - (view_top + MARGIN))
                } else {
                    0.0
                };
                if delta.abs() > 0.5 {
                    let max = f32::from(handle.max_offset().y);
                    let scrolled = (-f32::from(handle.offset().y) + delta).clamp(0.0, max);
                    handle.set_offset(point(handle.offset().x, px(-scrolled)));
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
}

impl ConcedeRoot {
    /// Move the map selection one step through the tree. Returns whether it moved
    /// (stepping out of a top-level node doesn't, which zooms out to Level 1).
    pub(crate) fn map_step(&mut self, step: MapStep) -> bool {
        let Some(path) = self
            .ws
            .structure()
            .and_then(|map| map.step(&self.ws.map_selected, step))
        else {
            return false;
        };
        self.ws.map_selected = path;
        self.ws.map_reveal.set(true);
        true
    }

    /// A click on the node at `path`: select it; a double-click does what Enter does.
    fn map_click(&mut self, path: Vec<usize>, clicks: usize) {
        self.ws.map_selected = path;
        if clicks >= 2 {
            self.map_open();
        }
    }

    /// Enter or double-click on Level 3: a type or member opens its code (Level 4); a
    /// namespace, or anything without a single place in a file, opens up instead.
    pub(crate) fn map_open(&mut self) {
        if !self.open_code() {
            self.map_step(MapStep::Into);
        }
    }

    /// The map view's body: loading/empty states, or the map plus a breadcrumb bar.
    pub(crate) fn map_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let map = match (&self.ws.map, self.ws.structure()) {
            (MapState::Loading, _) => {
                return centered_message("Reading the code structure…".to_owned());
            }
            (MapState::Failed(message), _) => return centered_message(message.clone()),
            (_, Some(map)) if !map.roots.is_empty() => map,
            (_, Some(_)) if self.ws.component.is_some() => {
                return centered_message("This project has no C# types.".to_owned());
            }
            _ => {
                return centered_message(
                    "No C# files found here. The Code Map reads C# for now.".to_owned(),
                );
            }
        };

        let mut painter = Painter {
            selected: &self.ws.map_selected,
            compact: map.nodes().nth(DETAIL_BUDGET).is_some(),
            next_id: 0,
            scroll: &self.ws.map_scroll,
            reveal: &self.ws.map_reveal,
        };

        // Namespaces each get a region; types declared outside any namespace share
        // one "global" region at the end. Roots keep their indices for navigation.
        let mut sections: Vec<AnyElement> = Vec::new();
        let mut global: Vec<AnyElement> = Vec::new();
        for (index, root) in map.roots.iter().enumerate() {
            if root.kind.is_namespace() {
                sections.push(self.namespace_section(root, vec![index], &mut painter, cx));
            } else {
                global.push(self.type_card(root, vec![index], false, &mut painter, cx));
            }
        }
        if !global.is_empty() {
            sections.push(section_frame(
                false,
                div()
                    .px_2()
                    .text_color(rgb(MUTED))
                    .child("global namespace")
                    .into_any_element(),
                global,
            ));
        }

        let scroll = div()
            .id("map-scroll")
            .flex()
            .flex_col()
            .size_full()
            .gap_4()
            .p_4()
            .overflow_y_scroll()
            .track_scroll(&self.ws.map_scroll)
            .on_scroll(cx.listener(|_this, _ev, _window, cx| cx.notify()))
            .children(sections);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(scroll)
                    .children(vertical_scrollbar(&self.ws.map_scroll, cx)),
            )
            .child(self.map_breadcrumb(map))
            .into_any_element()
    }

    /// The bottom bar: where the selection is (namespace › type › member) and its
    /// declaration site.
    fn map_breadcrumb(&self, map: &CodeMap) -> AnyElement {
        let trail = map.ancestry(&self.ws.map_selected);
        let mut bar = div()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(rgb(DIVIDER))
            .text_sm();
        for (i, node) in trail.iter().enumerate() {
            if i > 0 {
                bar = bar.child(div().text_color(rgb(FAINT)).child("›"));
            }
            let last = i + 1 == trail.len();
            bar = bar.child(
                div()
                    .text_color(rgb(if last { TEXT } else { MUTED }))
                    .child(node.name.clone()),
            );
        }
        if let Some(node) = trail.last() {
            bar = bar
                .child(div().text_color(rgb(FAINT)).child(node.kind.label()))
                .child(div().flex_1())
                .child(div().text_color(rgb(MUTED)).child(location_label(node)));
        }
        bar.into_any_element()
    }

    fn namespace_section(
        &self,
        node: &MapNode,
        path: Vec<usize>,
        painter: &mut Painter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = painter.selected == path.as_slice();
        let active = is_within(painter.selected, &path);
        let types = node.children.iter().filter(|c| c.kind.is_type()).count();
        let files: std::collections::BTreeSet<&str> =
            node.locations.iter().map(|l| l.path.as_str()).collect();
        let summary = format!(
            "{types} type{} · {} file{}",
            if types == 1 { "" } else { "s" },
            files.len(),
            if files.len() == 1 { "" } else { "s" },
        );

        let click_path = path.clone();
        let header = div()
            .id(("map-node", painter.id()))
            .relative()
            .flex()
            .items_baseline()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(rgb(ROW_SELECTED)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
            .on_click(
                cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                    this.map_click(click_path.clone(), ev.click_count());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .text_color(rgb(kind_color(NodeKind::Namespace)))
                    .text_sm()
                    .child("namespace"),
            )
            .child(div().text_lg().child(node.name.clone()))
            .child(div().text_sm().text_color(rgb(FAINT)).child(summary))
            .children(self.changed_types_note(node))
            .when(selected, |d| d.child(painter.reveal_marker()));

        // Away from the selection everything is a chip. So it is in a namespace too big to
        // draw in full, except the type being looked at.
        let crowded = painter.compact && node_count(node) > SECTION_BUDGET;
        let cards = node
            .children
            .iter()
            .enumerate()
            .map(|(i, child)| {
                let mut child_path = path.clone();
                child_path.push(i);
                let chip = painter.compact && !active
                    || crowded && !is_within(painter.selected, &child_path);
                if chip {
                    self.type_chip(child, child_path, painter, cx)
                } else {
                    self.type_card(child, child_path, false, painter, cx)
                }
            })
            .collect();

        section_frame(active, header.into_any_element(), cards)
    }

    /// A type as a card: a header (kind badge, name, size) and its members, with
    /// nested types drawn as cards inside it.
    fn type_card(
        &self,
        node: &MapNode,
        path: Vec<usize>,
        nested: bool,
        painter: &mut Painter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = painter.selected == path.as_slice();
        let active = is_within(painter.selected, &path);
        let color = kind_color(node.kind);
        // What the agent saw (ADR 0024): red for affected code it never opened, blue for
        // code it read without changing.
        let sight = self.ws.sight.as_ref();
        let blind = sight.and_then(|s| s.blind_spot(node)).is_some();
        let read = !blind && sight.is_some_and(|s| s.read_only(node));
        // Change heat, like Level 1's boxes: the border says it changed, the fill how much.
        let heat = self.node_heat(node);

        let click_path = path.clone();
        let header = div()
            .id(("map-node", painter.id()))
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_t_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(rgb(ROW_SELECTED)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
            .on_click(
                cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                    this.map_click(click_path.clone(), ev.click_count());
                    cx.notify();
                }),
            )
            .child(badge(kind_glyph(node.kind), color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(TEXT))
                    .child(node.name.clone()),
            )
            // The agents of the newest run that touched this type's files (ADR 0028).
            .children(crate::team_view::touch_dots(
                &self
                    .team
                    .agents_on(node.locations.iter().map(|l| l.path.as_str())),
            ))
            .when(blind, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(crate::sight::BLIND_COLOR))
                        // Short, so the name keeps its room; the bars say "no recorded read".
                        .child("unread"),
                )
            })
            .when(read, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(crate::sight::READ_COLOR))
                        .child("read"),
                )
            })
            .when(node.locations.len() > 1, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(FAINT))
                        .child(format!("{} parts", node.locations.len())),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .child(format!("{}L", node_lines(node))),
            )
            .when(selected, |d| d.child(painter.reveal_marker()));

        // Collapse long cards unless the selection is inside them.
        let members = node.children.len();
        let collapse = members > COLLAPSE_OVER && !active;
        let shown = if collapse { COLLAPSED_SHOW } else { members };

        let mut body = div().flex().flex_col().py_1();
        for (i, child) in node.children.iter().enumerate().take(shown) {
            let mut child_path = path.clone();
            child_path.push(i);
            body = body.child(if child.kind.is_type() {
                div()
                    .px_1()
                    .py_1()
                    .child(self.type_card(child, child_path, true, painter, cx))
                    .into_any_element()
            } else {
                self.member_row(child, child_path, painter, cx)
            });
        }
        if collapse {
            body = body.child(
                div()
                    .px_2()
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .child(format!("+{} more", members - shown))
                    // A hidden member that changed must not hide the change.
                    .children({
                        let hidden: Vec<(Heat, bool)> = node.children[shown..]
                            .iter()
                            .filter_map(|m| self.node_heat(m))
                            .collect();
                        let loudest = hidden
                            .iter()
                            .copied()
                            .max_by_key(|(h, loud)| (*loud, h.unreviewed));
                        loudest.map(|l| {
                            div()
                                .ml_1()
                                .text_color(rgb(heat_edge(l)))
                                .child(format!("· {} changed", hidden.len()))
                        })
                    }),
            );
        }

        div()
            .flex()
            .flex_col()
            .when(nested, |d| d.w_full())
            .when(!nested, |d| d.w(px(CARD_WIDTH)))
            .rounded_md()
            .bg(rgb(heat_fill(PANEL, heat)))
            .border_1()
            .border_color(rgb(if selected {
                ACCENT
            } else if let Some(heat) = heat {
                heat_edge(heat)
            } else if self.lens_ripple(node) {
                crate::levels::RIPPLE
            } else if blind {
                crate::sight::BLIND_COLOR
            } else if read {
                crate::sight::READ_COLOR
            } else if active {
                CARD_ACTIVE
            } else {
                DIVIDER
            }))
            .child(header)
            .when(members > 0, |d| {
                d.child(div().h(px(1.0)).bg(rgb(DIVIDER))).child(body)
            })
            .into_any_element()
    }

    /// A type zoomed out: badge, name and member count, for namespaces away from the
    /// selection on a big map. Selecting inside the namespace expands it to cards.
    fn type_chip(
        &self,
        node: &MapNode,
        path: Vec<usize>,
        painter: &mut Painter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let click_path = path;
        let sight = self.ws.sight.as_ref();
        let heat = self.node_heat(node);
        let border = if let Some(heat) = heat {
            heat_edge(heat)
        } else if self.lens_ripple(node) {
            crate::levels::RIPPLE
        } else if sight.and_then(|s| s.blind_spot(node)).is_some() {
            crate::sight::BLIND_COLOR
        } else if sight.is_some_and(|s| s.read_only(node)) {
            crate::sight::READ_COLOR
        } else {
            DIVIDER
        };
        div()
            .id(("map-node", painter.id()))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(rgb(heat_fill(PANEL, heat)))
            .border_1()
            .border_color(rgb(border))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(ROW_HOVER)))
            .on_click(
                cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                    this.map_click(click_path.clone(), ev.click_count());
                    cx.notify();
                }),
            )
            .child(badge(kind_glyph(node.kind), kind_color(node.kind)))
            .child(div().text_sm().text_color(rgb(MUTED)).child(format!(
                "{}  {}",
                node.name,
                node.children.len()
            )))
            .into_any_element()
    }

    fn member_row(
        &self,
        node: &MapNode,
        path: Vec<usize>,
        painter: &mut Painter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = painter.selected == path.as_slice();
        let heat = self.node_heat(node);
        let click_path = path;
        div()
            .id(("map-node", painter.id()))
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(ROW_HEIGHT))
            .text_sm()
            .cursor_pointer()
            .when(!selected && heat.is_some(), |d| {
                d.bg(rgb(heat_fill(PANEL, heat)))
            })
            .when(selected, |d| d.bg(rgb(ROW_SELECTED)))
            // Rows have no border, so a changed one gets an edge in the change colour: the
            // fill alone is too faint for a small change.
            .children(heat.map(|h| {
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(rgb(heat_edge(h)))
            }))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
            .on_click(
                cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                    this.map_click(click_path.clone(), ev.click_count());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(26.0))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(kind_color(node.kind)))
                    .child(kind_glyph(node.kind)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if selected { TEXT } else { MUTED }))
                    .child(node.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(3.0))
                    .w(px(size_bar_width(node_lines(node))))
                    .rounded_full()
                    .bg(rgb(SIZE_BAR)),
            )
            .when(selected, |d| d.child(painter.reveal_marker()))
            .into_any_element()
    }
}

impl ConcedeRoot {
    /// A node's change heat under the current layer: `(heat, loud)`. Under the story
    /// lens (zoomed in from Level 2) the story's own lines replace the change set, like
    /// the lens owns the colour on Level 1.
    pub(crate) fn node_heat(&self, node: &MapNode) -> Option<(Heat, bool)> {
        if let Some(lens) = &self.ws.lens_nodes {
            return lens.changed.get(&node.id).map(|h| (*h, true));
        }
        self.ws.heat()?.node(&node.id, self.ws.change_layer)
    }

    /// Under the story lens: the type uses one the story changed (one step).
    pub(crate) fn lens_ripple(&self, node: &MapNode) -> bool {
        self.ws
            .lens_nodes
            .as_ref()
            .is_some_and(|l| l.ripple.contains(&node.id))
    }

    /// How many types under `node` changed, in their change colour (`None`: none did).
    fn changed_types_note(&self, node: &MapNode) -> Option<AnyElement> {
        let heat = self.ws.heat()?;
        let changed: Vec<(Heat, bool)> = node
            .descendants()
            .filter(|n| n.kind.is_type())
            .filter_map(|n| heat.node(&n.id, self.ws.change_layer))
            .collect();
        if changed.is_empty() {
            return None;
        }
        let loudest = changed
            .iter()
            .copied()
            .max_by_key(|(h, loud)| (*loud, h.unreviewed))?;
        Some(
            div()
                .text_sm()
                .text_color(rgb(heat_edge(loudest)))
                .child(format!("· {} changed", changed.len()))
                .into_any_element(),
        )
    }
}

/// A changed node's fill: loud for uncommitted work, quiet for the branch's commits.
fn heat_fill(base: u32, heat: Option<(Heat, bool)>) -> u32 {
    match heat {
        Some((h, true)) => crate::heat::heat_bg(base, h),
        Some((h, false)) => crate::heat::quiet_bg(base, h),
        None => base,
    }
}

/// A changed node's border.
fn heat_edge((heat, loud): (Heat, bool)) -> u32 {
    if loud {
        crate::heat::heat_color(heat)
    } else {
        crate::heat::quiet_border(heat)
    }
}

/// A namespace-level region: a header above a wrapping grid of cards.
fn section_frame(active: bool, header: AnyElement, cards: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .bg(rgb(NAMESPACE_BG))
        .border_1()
        .border_color(rgb(if active { SECTION_ACTIVE } else { DIVIDER }))
        .child(header)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .children(cards),
        )
        .into_any_element()
}

/// A small coloured badge holding a kind glyph.
fn badge(glyph: &'static str, color: u32) -> AnyElement {
    div()
        .flex_none()
        .min_w(px(18.0))
        .h(px(18.0))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(color))
        .text_xs()
        .text_color(rgb(color))
        .child(glyph)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_stir_when_their_heat_changes_but_not_when_it_goes() {
        let heat = |lines: u32| Heat {
            changed_lines: lines,
            unreviewed: true,
        };
        let of = |live: &[(&str, u32)], all: &[(&str, u32)]| ChangeHeat {
            live: live
                .iter()
                .map(|&(id, n)| (id.to_owned(), heat(n)))
                .collect(),
            components: all
                .iter()
                .map(|&(id, n)| (id.to_owned(), heat(n)))
                .collect(),
            ..ChangeHeat::default()
        };
        let before = of(&[("Core", 3)], &[("Core", 3), ("Web", 10)]);
        // Core grew, Infra is new, Web's committed work is unchanged, Api was reverted.
        let after = of(
            &[("Core", 5), ("Infra", 1)],
            &[("Core", 5), ("Infra", 1), ("Web", 10)],
        );
        assert_eq!(after.stirred(&before), ["Core", "Infra"]);
        assert!(after.stirred(&after).is_empty());
        assert!(ChangeHeat::default().stirred(&before).is_empty());
    }

    #[test]
    fn size_bar_grows_sublinearly_and_caps() {
        assert!(size_bar_width(1) < size_bar_width(4));
        // sqrt: 16x the lines is 4x the width.
        assert_eq!(size_bar_width(16), 4.0 * size_bar_width(1));
        assert_eq!(size_bar_width(10_000), 56.0);
    }

    #[test]
    fn within_means_same_or_descendant() {
        assert!(is_within(&[0, 1, 2], &[0, 1]));
        assert!(is_within(&[0, 1], &[0, 1]));
        assert!(!is_within(&[0], &[0, 1]));
        assert!(!is_within(&[1, 0], &[0]));
    }
}
