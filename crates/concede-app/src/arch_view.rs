//! The architecture level (Level 1, ADR 0015, ADR 0019): the repository's components as
//! boxes with their dependency arrows — the home view when a repository has projects.
//!
//! Everything geometric comes from core: `concede_core::layout` places the boxes and
//! `route_edges` attaches the arrows. This module only turns those coordinates into
//! elements: boxes positioned absolutely, and every arrow painted in one `canvas`
//! underneath them from the same coordinates (no element-bounds round-trip).

use concede_core::{
    CodeMap, ComponentMap, DepStatus, Heat, Layout, LayoutNode, LayoutOptions, Route, layout_with,
    redundant_edges, route_edges,
};
use gpui::{
    AnyElement, Bounds, Context, Hsla, PathBuilder, Pixels, Point, canvas, div, point, prelude::*,
    px, rgb,
};

use crate::heat;
use crate::levels::{LENS, LENS_BG, LensStory, RIPPLE};
use crate::map_view::{ChangeHeat, ChangeLayer};
use crate::workspace::ZoomLevel;
use crate::{
    ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, TEXT, centered_message,
    horizontal_scrollbar, vertical_scrollbar,
};

const BOX_WIDTH: f32 = 196.0;
const BOX_HEIGHT: f32 = 52.0;
/// Space around the laid-out graph inside the scroll area.
const PAD: f32 = 28.0;
/// Space kept around a box scrolled into view.
const REVEAL_GAP: f32 = 16.0;
const ARROW_LENGTH: f32 = 9.0;
const ARROW_HALF_WIDTH: f32 = 4.5;
/// How far below a layer a sideways (same-layer) arrow dips.
const U_DEPTH: f32 = 36.0;
/// How far apart the two arrows of a two-way dependency attach.
const TWO_WAY_GAP: f32 = 8.0;
/// The id of the node that holds every test project. The layout breaks ties by id, and
/// `~` sorts after letters, so the group ends up last in its layer.
const TESTS_ID: &str = "~tests";

// Arrow colours by dependency status, and for the selection's own edges.
const EDGE_DECLARED: u32 = 0x737885;
const EDGE_TRANSITIVE: u32 = 0x585c68;
const EDGE_UNUSED: u32 = 0x5a5a64;
const EDGE_UNDECLARED: u32 = 0xe06c75;
const EDGE_DIMMED: u32 = 0x34343b;
const EDGE_INCOMING: u32 = 0x6fd3b8;
const BOX_ACTIVE: u32 = 0x2c2f3a;
const GROUP_BG: u32 = 0x222226;

/// One box on Level 1: a project, or a group of projects (all the tests).
pub(crate) struct ArchNode {
    /// Stable id: the component id, or [`TESTS_ID`] for the group.
    pub(crate) id: String,
    /// Full display name (`Infrastructure.Persistence`, or `Tests`).
    pub(crate) name: String,
    /// The component indices this box stands for.
    pub(crate) members: Vec<usize>,
    pub(crate) group: bool,
    types: u32,
}

impl ArchNode {
    /// How many types the box holds.
    pub(crate) fn types(&self) -> u32 {
        self.types
    }

    /// The name split for a two-line label: the dotted prefix (`Infrastructure.`), shown
    /// small, and the last segment (`Persistence`), shown large.
    fn label(&self) -> (Option<&str>, &str) {
        match self.name.rfind('.') {
            Some(dot) if !self.group && dot > 0 && dot + 1 < self.name.len() => {
                (Some(&self.name[..=dot]), &self.name[dot + 1..])
            }
            _ => (None, &self.name),
        }
    }
}

/// A dependency between two boxes, rolled up from the component edges.
#[derive(Debug, Clone)]
struct ArchEdge {
    from: usize,
    to: usize,
    status: DepStatus,
    count: u32,
    /// Covered by a longer chain of declared references: left out of the overview.
    implied: bool,
    /// Leaves a group (the tests): their uses are everywhere and say nothing about the
    /// architecture, so they show only when the group is selected.
    from_group: bool,
}

impl ArchEdge {
    /// Declared references are the structure: they decide the layers.
    fn structural(&self) -> bool {
        matches!(self.status, DepStatus::Declared | DepStatus::DeclaredUnused)
    }

    /// Drawn in the plain overview: the declared skeleton, and every undeclared use.
    fn in_overview(&self) -> bool {
        !self.from_group
            && (self.status == DepStatus::Undeclared || (self.structural() && !self.implied))
    }
}

/// A story seen on Level 1 (Level 2): files touched per box, and the ripple.
pub(crate) struct Lens {
    pub(crate) touched: Vec<u32>,
    pub(crate) ripple: Vec<bool>,
}

/// Level 1, ready to draw: computed once on the background task with the map.
pub(crate) struct ArchModel {
    pub(crate) components: ComponentMap,
    pub(crate) nodes: Vec<ArchNode>,
    edges: Vec<ArchEdge>,
    layout: Layout,
    /// Routes of the overview's edges (the selection's are routed on demand).
    routes: Vec<Route>,
    /// Node indices in reading order (layer by layer, left to right): the order `j`/`k`
    /// walk.
    pub(crate) order: Vec<usize>,
    /// Each node's Level 3 slice, by node index (zooming in costs nothing).
    pub(crate) structures: Vec<CodeMap>,
}

impl ArchModel {
    /// Group the components into boxes, lay them out and precompute each box's structure.
    /// `None` when there are no components (Level 3 is home then).
    pub(crate) fn build(code: &CodeMap, components: ComponentMap) -> Option<Self> {
        if components.components.is_empty() {
            return None;
        }
        let (nodes, node_of) = group_nodes(&components);
        let mut edges = roll_up_edges(&components, &node_of);
        mark_group_edges(&mut edges, &nodes);

        let ids = |e: &ArchEdge| (nodes[e.from].id.clone(), nodes[e.to].id.clone());
        let layout_nodes: Vec<LayoutNode> = nodes
            .iter()
            .map(|n| LayoutNode {
                id: n.id.clone(),
                width: BOX_WIDTH,
                height: BOX_HEIGHT,
            })
            .collect();
        let all: Vec<(String, String)> = edges.iter().map(ids).collect();
        let skeleton: Vec<(String, String)> = edges
            .iter()
            .filter(|e| e.structural() && !e.implied && !e.from_group)
            .map(ids)
            .collect();
        let overview: Vec<(String, String)> =
            edges.iter().filter(|e| e.in_overview()).map(ids).collect();
        let opts = layout_options();
        let mut layout = layout_with(&layout_nodes, &all, &skeleton, opts);
        // A group sits in a row of its own above everything: lay out once without it,
        // then again with it pointing at the top row (which keeps the rest unchanged).
        if let Some(group) = nodes.iter().find(|n| n.group) {
            let mut lifted = skeleton.clone();
            lifted.extend(
                layout
                    .nodes
                    .iter()
                    .filter(|p| p.layer == 0 && p.id != group.id)
                    .map(|p| (group.id.clone(), p.id.clone())),
            );
            layout = layout_with(&layout_nodes, &all, &lifted, opts);
        }
        let routes = route_edges(&layout, &overview, opts.orientation);

        let mut order: Vec<usize> = (0..nodes.len()).collect();
        let key = |i: usize| {
            layout
                .get(&nodes[i].id)
                .map_or((usize::MAX, 0.0), |p| (p.layer, p.x))
        };
        order.sort_by(|&a, &b| {
            let (ka, kb) = (key(a), key(b));
            ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
        });

        let structures = nodes
            .iter()
            .map(|n| {
                code.retain_types(|t| {
                    t.locations
                        .first()
                        .and_then(|l| components.owner_of(l.path.as_str()))
                        .and_then(|c| components.components.iter().position(|x| x.id == c.id))
                        .is_some_and(|i| n.members.contains(&i))
                })
            })
            .collect();

        Some(Self {
            components,
            nodes,
            edges,
            layout,
            routes,
            order,
            structures,
        })
    }

    /// The node index at reading-order position `pos`.
    pub(crate) fn at(&self, pos: usize) -> Option<usize> {
        self.order.get(pos).copied()
    }

    /// The total drawing size, padding included (with room below the last layer for
    /// sideways arrows).
    fn canvas_size(&self) -> (f32, f32) {
        (
            self.layout.width + 2.0 * PAD,
            self.layout.height + 2.0 * PAD + U_DEPTH,
        )
    }

    /// A small picture of the architecture for the portfolio card: the boxes as blocks
    /// and the skeleton's arrows as lines, scaled to fit.
    pub(crate) fn thumbnail(&self) -> AnyElement {
        const W: f32 = 306.0;
        const H: f32 = 120.0;
        let scale = (W / self.layout.width.max(1.0))
            .min(H / self.layout.height.max(1.0))
            .min(0.5);
        let (dx, dy) = (
            (W - self.layout.width * scale) / 2.0,
            (H - self.layout.height * scale) / 2.0,
        );
        let at = |x: f32, y: f32| (dx + x * scale, dy + y * scale);
        let blocks: Vec<(f32, f32, f32, f32, bool)> = self
            .layout
            .nodes
            .iter()
            .map(|p| {
                let (x, y) = at(p.x, p.y);
                let group = self.nodes.iter().any(|n| n.id == p.id && n.group);
                (x, y, p.width * scale, p.height * scale, group)
            })
            .collect();
        let lines: Vec<((f32, f32), (f32, f32))> = self
            .routes
            .iter()
            .map(|r| {
                let centre = |id: &str, y: f32| {
                    let x = self.layout.get(id).map_or(0.0, |p| p.x + p.width / 2.0);
                    at(x, y)
                };
                (centre(&r.from, r.start.1), centre(&r.to, r.end.1))
            })
            .collect();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let o = bounds.origin;
                for &((x0, y0), (x1, y1)) in &lines {
                    let mut line = PathBuilder::stroke(px(1.0));
                    line.move_to(point(o.x + px(x0), o.y + px(y0)));
                    let mid = (y0 + y1) / 2.0;
                    line.cubic_bezier_to(
                        point(o.x + px(x1), o.y + px(y1)),
                        point(o.x + px(x0), o.y + px(mid)),
                        point(o.x + px(x1), o.y + px(mid)),
                    );
                    if let Ok(path) = line.build() {
                        window.paint_path(path, Hsla::from(rgb(EDGE_DECLARED)));
                    }
                }
                for &(x, y, w, h, group) in &blocks {
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(o.x + px(x), o.y + px(y)), gpui::size(px(w), px(h))),
                        rgb(if group { GROUP_BG } else { BOX_ACTIVE }),
                    ));
                    window.paint_quad(gpui::outline(
                        Bounds::new(point(o.x + px(x), o.y + px(y)), gpui::size(px(w), px(h))),
                        rgb(DIVIDER),
                        gpui::BorderStyle::Solid,
                    ));
                }
            },
        )
        .w(px(W))
        .h(px(H))
        .into_any_element()
    }

    /// How many box-to-box dependencies there are.
    pub(crate) fn dependency_count(&self) -> usize {
        self.edges.len()
    }

    /// The project most others depend on (most incoming arrows, groups aside).
    pub(crate) fn most_depended_on(&self) -> Option<usize> {
        (0..self.nodes.len())
            .filter(|&i| !self.nodes[i].group)
            .max_by_key(|&i| (self.into(i).count(), std::cmp::Reverse(i)))
    }

    /// The story lens over these boxes: how many of `files` each box owns, and which
    /// boxes depend (directly or through others) on a touched one — the ripple.
    pub(crate) fn lens(&self, files: &[String]) -> Lens {
        let mut touched = vec![0u32; self.nodes.len()];
        for file in files {
            let Some(owner) = self.components.owner_of(file) else {
                continue;
            };
            let Some(c) = self
                .components
                .components
                .iter()
                .position(|c| c.id == owner.id)
            else {
                continue;
            };
            if let Some(n) = self.nodes.iter().position(|n| n.members.contains(&c)) {
                touched[n] += 1;
            }
        }
        let mut ripple = vec![false; self.nodes.len()];
        let mut stack: Vec<usize> = (0..touched.len()).filter(|&i| touched[i] > 0).collect();
        while let Some(at) = stack.pop() {
            for e in self.into(at) {
                if touched[e.from] == 0 && !ripple[e.from] {
                    ripple[e.from] = true;
                    stack.push(e.from);
                }
            }
        }
        Lens { touched, ripple }
    }

    /// The change heat of box `i` under `layer`: the sum over the components it stands for
    /// (one, except the tests group), and whether any of it is loud (uncommitted). Loud
    /// members win: a box with work in progress reads loud, sized by that work alone.
    /// `None` when none of them shows a change.
    fn box_heat(&self, i: usize, heat: &ChangeHeat, layer: ChangeLayer) -> Option<(Heat, bool)> {
        let mut acc: Option<(Heat, bool)> = None;
        for &m in &self.nodes[i].members {
            let Some((part, loud)) = heat.component(&self.components.components[m].id, layer)
            else {
                continue;
            };
            acc = Some(match acc {
                None => (part, loud),
                // A loud part replaces a quiet sum; parts of the same loudness add up.
                Some((_, false)) if loud => (part, true),
                Some((a, a_loud)) if a_loud == loud => (
                    Heat {
                        changed_lines: a.changed_lines + part.changed_lines,
                        unreviewed: a.unreviewed || part.unreviewed,
                    },
                    loud,
                ),
                Some(a) => a,
            });
        }
        acc
    }

    /// Edges out of node `i`.
    fn out_of(&self, i: usize) -> impl Iterator<Item = &ArchEdge> {
        self.edges.iter().filter(move |e| e.from == i)
    }

    /// Edges into node `i`.
    fn into(&self, i: usize) -> impl Iterator<Item = &ArchEdge> {
        self.edges.iter().filter(move |e| e.to == i)
    }
}

fn layout_options() -> LayoutOptions {
    LayoutOptions {
        layer_gap: 60.0,
        node_gap: 28.0,
        sink_sources: true,
        ..LayoutOptions::default()
    }
}

/// One box per non-test component, plus one box for all test projects (if any). Returns
/// the boxes and, per component index, its box index.
fn group_nodes(components: &ComponentMap) -> (Vec<ArchNode>, Vec<usize>) {
    let mut nodes = Vec::new();
    let mut node_of = vec![0; components.components.len()];
    let mut tests = Vec::new();
    for (i, c) in components.components.iter().enumerate() {
        if c.is_test {
            tests.push(i);
            continue;
        }
        node_of[i] = nodes.len();
        nodes.push(ArchNode {
            id: c.id.clone(),
            name: c.name.clone(),
            members: vec![i],
            group: false,
            types: c.type_count,
        });
    }
    if !tests.is_empty() {
        for &i in &tests {
            node_of[i] = nodes.len();
        }
        nodes.push(ArchNode {
            id: TESTS_ID.to_owned(),
            name: "Tests".to_owned(),
            types: tests
                .iter()
                .map(|&i| components.components[i].type_count)
                .sum(),
            members: tests,
            group: true,
        });
    }
    (nodes, node_of)
}

/// Roll the component edges up onto the boxes. Edges inside one box disappear; parallel
/// edges merge (counts add up, and the status is the most telling one: undeclared, then
/// declared, then declared-unused, then transitive). Implied is recomputed on the boxes:
/// a declared edge another declared path covers is implied, transitive always is.
fn roll_up_edges(components: &ComponentMap, node_of: &[usize]) -> Vec<ArchEdge> {
    use std::collections::BTreeMap;
    let index: BTreeMap<&str, usize> = components
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();
    // (used?, declared?, undeclared?, count) per box pair.
    let mut merged: BTreeMap<(usize, usize), (bool, bool, bool, u32)> = BTreeMap::new();
    for e in &components.edges {
        let (Some(&f), Some(&t)) = (index.get(e.from.as_str()), index.get(e.to.as_str())) else {
            continue;
        };
        let (from, to) = (node_of[f], node_of[t]);
        if from == to {
            continue;
        }
        let entry = merged.entry((from, to)).or_default();
        entry.0 |= e.count > 0;
        entry.1 |= matches!(e.status, DepStatus::Declared | DepStatus::DeclaredUnused);
        entry.2 |= e.status == DepStatus::Undeclared;
        entry.3 += e.count;
    }
    let mut edges: Vec<ArchEdge> = merged
        .into_iter()
        .map(
            |((from, to), (used, declared, undeclared, count))| ArchEdge {
                from,
                to,
                status: match (undeclared, declared, used) {
                    (true, ..) => DepStatus::Undeclared,
                    (false, true, true) => DepStatus::Declared,
                    (false, true, false) => DepStatus::DeclaredUnused,
                    (false, false, _) => DepStatus::Transitive,
                },
                count,
                implied: false,
                from_group: false,
            },
        )
        .collect();
    let structural: Vec<usize> = (0..edges.len())
        .filter(|&i| edges[i].structural())
        .collect();
    let pairs: Vec<(String, String)> = structural
        .iter()
        .map(|&i| (edges[i].from.to_string(), edges[i].to.to_string()))
        .collect();
    for (k, redundant) in redundant_edges(&pairs).into_iter().enumerate() {
        edges[structural[k]].implied = redundant;
    }
    for e in &mut edges {
        if e.status == DepStatus::Transitive {
            e.implied = true;
        }
    }
    edges
}

/// Mark the edges leaving a group box.
fn mark_group_edges(edges: &mut [ArchEdge], nodes: &[ArchNode]) {
    for e in edges {
        e.from_group = nodes[e.from].group;
    }
}

/// How one arrow is drawn.
#[derive(Debug, Clone, PartialEq)]
struct ArrowStyle {
    color: u32,
    width: f32,
    dashed: bool,
}

/// An arrow's look from its status and use count, and whether it touches the selection.
/// The selection's outgoing edges are accented and incoming ones teal; unrelated edges
/// fade, except used-but-undeclared, which always stays red (it's the signal).
fn arrow_style(status: DepStatus, count: u32, relation: Relation) -> ArrowStyle {
    // Thickness grows with use, slowly: 1 use = 1px, ~90 uses ≈ 3.3px.
    let weight = (1.0 + (count.max(1) as f32).log2() * 0.35).min(3.5);
    let (mut color, width, dashed) = match status {
        DepStatus::Declared => (EDGE_DECLARED, weight, false),
        DepStatus::Transitive => (EDGE_TRANSITIVE, weight, false),
        DepStatus::DeclaredUnused => (EDGE_UNUSED, 1.0, true),
        DepStatus::Undeclared => (EDGE_UNDECLARED, weight.max(1.5), false),
    };
    match relation {
        Relation::Outgoing if status != DepStatus::Undeclared => color = ACCENT,
        Relation::Incoming if status != DepStatus::Undeclared => color = EDGE_INCOMING,
        Relation::Unrelated if status != DepStatus::Undeclared => color = EDGE_DIMMED,
        _ => {}
    }
    ArrowStyle {
        color,
        width,
        dashed,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    Outgoing,
    Incoming,
    Unrelated,
}

/// One arrow to paint: its route (in canvas coordinates) and style.
struct Arrow {
    start: (f32, f32),
    /// The lane through intermediate layers (pairs of band entry/exit points).
    waypoints: Vec<(f32, f32)>,
    end: (f32, f32),
    forward: bool,
    style: ArrowStyle,
}

impl Arrow {
    /// Both ends on one layer: drawn as a U below it.
    fn sideways(&self) -> bool {
        !self.forward && self.waypoints.is_empty() && (self.start.1 - self.end.1).abs() < 0.5
    }
}

/// The points an arrow's line passes through: its start, its lane, and the base of its
/// head (just short of the target, which the head's tip touches).
fn arrow_points(arrow: &Arrow) -> Vec<(f32, f32)> {
    // Forward arrows enter their target from above, backward ones from below.
    let dir = if arrow.forward { 1.0 } else { -1.0 };
    let base = (arrow.end.0, arrow.end.1 - dir * ARROW_LENGTH);
    std::iter::once(arrow.start)
        .chain(arrow.waypoints.iter().copied())
        .chain(std::iter::once(base))
        .collect()
}

/// Paint one arrow: straight through each lane band, S-curves between, and a filled
/// head whose tip touches the target box. `origin` is the canvas's window position.
fn paint_arrow(arrow: &Arrow, origin: Point<Pixels>, window: &mut gpui::Window) {
    let at = |(x, y): (f32, f32)| point(origin.x + px(x), origin.y + px(y));
    let points = arrow_points(arrow);
    let (ex, ey) = arrow.end;
    let base_y = points.last().map_or(ey, |p| p.1);

    let mut line = PathBuilder::stroke(px(arrow.style.width));
    if arrow.style.dashed {
        line = line.dash_array(&[px(4.0), px(4.0)]);
    }
    line.move_to(at(points[0]));
    if arrow.sideways() {
        let ((sx, sy), (bx, by)) = (points[0], points[1]);
        line.cubic_bezier_to(at((bx, by)), at((sx, sy + U_DEPTH)), at((bx, by + U_DEPTH)));
    } else {
        for pair in points.windows(2) {
            let ((px0, py0), (px1, py1)) = (pair[0], pair[1]);
            if (px0 - px1).abs() < 0.5 {
                line.line_to(at((px1, py1)));
            } else {
                // Vertical tangents at both ends, so lines leave and enter boxes squarely.
                let half = (py1 - py0) / 2.0;
                line.cubic_bezier_to(at((px1, py1)), at((px0, py0 + half)), at((px1, py1 - half)));
            }
        }
    }
    let color = Hsla::from(rgb(arrow.style.color));
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }

    let mut head = PathBuilder::fill();
    head.move_to(at((ex, ey)));
    head.line_to(at((ex - ARROW_HALF_WIDTH, base_y)));
    head.line_to(at((ex + ARROW_HALF_WIDTH, base_y)));
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

/// How far to scroll so `span` is in view: as little as possible, within `0..=max`. A view
/// that hasn't been laid out yet stays put.
fn scroll_to_show(scrolled: f32, view: f32, max: f32, span: (f32, f32)) -> f32 {
    let (start, end) = span;
    if view <= 0.0 || (start >= scrolled && end <= scrolled + view) {
        return scrolled;
    }
    // Too big to fit, or before the view: show its start. Otherwise its end.
    let target = if start < scrolled || end - start > view {
        start
    } else {
        end - view
    };
    target.clamp(0.0, max.max(0.0))
}

impl ConcedeRoot {
    /// Move the Level 1 selection by `delta` in reading order, and scroll it into view.
    /// With nothing selected, the first move selects the first (or last) box.
    pub(crate) fn arch_step(&mut self, delta: isize) {
        let Some(arch) = self.ws.arch() else { return };
        let last = arch.order.len().saturating_sub(1);
        let next = match self.ws.arch_selected {
            None if delta < 0 => last,
            None => 0,
            Some(pos) => pos.saturating_add_signed(delta).min(last),
        };
        self.ws.arch_selected = Some(next);
        self.arch_reveal();
    }

    /// Select the box at reading-order position `pos` (a click).
    fn arch_select(&mut self, pos: usize) {
        self.ws.arch_selected = Some(pos);
    }

    /// Clear the Level 1 selection: back to the plain overview.
    pub(crate) fn arch_clear(&mut self) {
        self.ws.arch_selected = None;
    }

    /// The selected box's node index, if any.
    fn arch_selected_index(&self) -> Option<usize> {
        let pos = self.ws.arch_selected?;
        self.ws.arch()?.at(pos)
    }

    /// Scroll so the selected box is fully visible, using the layout's coordinates and
    /// the viewport measured in the last frame.
    fn arch_reveal(&self) {
        let Some(arch) = self.ws.arch() else { return };
        let Some(node) = self.arch_selected_index().map(|i| &arch.nodes[i]) else {
            return;
        };
        let Some(placed) = arch.layout.get(&node.id) else {
            return;
        };
        let handle = &self.ws.arch_scroll;
        let view = handle.bounds().size;
        let (offset, max) = (handle.offset(), handle.max_offset());
        let along = |start: f32, length: f32, offset, view, max| {
            let (view, max) = (f32::from(view), f32::from(max));
            px(-scroll_to_show(
                -f32::from(offset),
                view,
                max,
                (PAD + start - REVEAL_GAP, PAD + start + length + REVEAL_GAP),
            ))
        };
        handle.set_offset(point(
            along(placed.x, placed.width, offset.x, view.width, max.x),
            along(placed.y, placed.height, offset.y, view.height, max.y),
        ));
    }

    /// Scroll the selected box into view (after a jump back to Level 1).
    pub(crate) fn arch_reveal_selected(&self) {
        self.arch_reveal();
    }

    /// Zoom from Level 1 into the selected box's structure (Level 3).
    pub(crate) fn zoom_in(&mut self) {
        let Some(index) = self.arch_selected_index() else {
            return;
        };
        self.ws.component = Some(index);
        self.ws.zoomed_from = ZoomLevel::Architecture;
        self.ws.zoom = ZoomLevel::Structure;
        self.ws.map_selected = match self.ws.structure() {
            Some(map) if !map.roots.is_empty() => vec![0],
            _ => Vec::new(),
        };
        self.ws.map_scroll.set_offset(point(px(0.0), px(0.0)));
        self.ws.map_reveal.set(true);
        self.primed = false;
    }

    /// Zoom back out to the level we came from (Level 1, or the Level 2 lens), on the
    /// box we zoomed in from.
    pub(crate) fn zoom_out(&mut self) {
        if self.ws.arch().is_none() {
            return;
        }
        self.ws.zoom = self.ws.zoomed_from;
        self.ws.component = None;
        self.arch_reveal();
        self.primed = false;
    }

    /// The architecture view's body: the graph plus a bar describing the selection.
    pub(crate) fn arch_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(arch) = self.ws.arch() else {
            return centered_message("No projects found here.".to_owned());
        };
        // Level 2 is this view through a story lens; the lens replaces the selection.
        let lens = (self.ws.zoom == ZoomLevel::Story)
            .then(|| self.lens_story().map(|s| arch.lens(&s.files)))
            .flatten();
        let selected = match lens {
            Some(_) => None,
            None => self.arch_selected_index(),
        };
        // In the lens, an edge into a touched or rippling box from a rippling one carries
        // the story's effect.
        let in_ripple = |e: &ArchEdge| {
            lens.as_ref()
                .is_some_and(|l| l.ripple[e.from] && (l.touched[e.to] > 0 || l.ripple[e.to]))
        };

        // The overview draws the skeleton; a selection adds all of its own edges, which
        // are routed on demand (a handful of edges: microseconds).
        let relation = |e: &ArchEdge| match selected {
            Some(i) if i == e.from => Relation::Outgoing,
            Some(i) if i == e.to => Relation::Incoming,
            _ => Relation::Unrelated,
        };
        let shown: Vec<&ArchEdge> = arch
            .edges
            .iter()
            .filter(|e| {
                e.in_overview()
                    || relation(e) != Relation::Unrelated
                    // The lens adds direct, non-implied arrows into what the story touched
                    // (a test project's, say); the skeleton already carries the rest.
                    || (in_ripple(e)
                        && !e.implied
                        && lens.as_ref().is_some_and(|l| l.touched[e.to] > 0))
            })
            .collect();
        let routed;
        let routes: &[Route] = if selected.is_some() || lens.is_some() {
            let pairs: Vec<(String, String)> = shown
                .iter()
                .map(|e| (arch.nodes[e.from].id.clone(), arch.nodes[e.to].id.clone()))
                .collect();
            routed = route_edges(&arch.layout, &pairs, layout_options().orientation);
            &routed
        } else {
            &arch.routes
        };
        let id_of = |i: usize| arch.nodes[i].id.as_str();
        let mut arrows: Vec<Arrow> = routes
            .iter()
            .filter_map(|route| {
                let edge = shown
                    .iter()
                    .find(|e| id_of(e.from) == route.from && id_of(e.to) == route.to)?;
                let shift = |(x, y): (f32, f32)| (x + PAD, y + PAD);
                // Lines meet at the middle of each box side, so a box has one entry and one
                // exit point instead of a row of arrowheads.
                // When both directions are drawn (a cycle), the pair splits apart a little.
                let two_way = shown
                    .iter()
                    .any(|e| id_of(e.from) == route.to && id_of(e.to) == route.from);
                let nudge = match (two_way, route.forward) {
                    (false, _) => 0.0,
                    (true, true) => -TWO_WAY_GAP,
                    (true, false) => TWO_WAY_GAP,
                };
                let centre = |id: &str, (x, y): (f32, f32)| {
                    arch.layout
                        .get(id)
                        .map_or((x, y), |p| (p.x + p.width / 2.0 + nudge, y))
                };
                Some(Arrow {
                    start: shift(centre(&route.from, route.start)),
                    waypoints: route.waypoints.iter().copied().map(shift).collect(),
                    end: shift(centre(&route.to, route.end)),
                    forward: route.forward,
                    style: match &lens {
                        None => arrow_style(edge.status, edge.count, relation(edge)),
                        Some(l) => {
                            let mut style =
                                arrow_style(edge.status, edge.count, Relation::Unrelated);
                            if in_ripple(edge) {
                                style.color = if l.touched[edge.to] > 0 { LENS } else { RIPPLE };
                            }
                            style
                        }
                    },
                })
            })
            .collect();
        // Selected edges paint last, on top of the faded ones.
        arrows.sort_by_key(|a| a.style.color != EDGE_DIMMED);

        let (width, height) = arch.canvas_size();
        let lines = canvas(
            |_bounds, _window, _cx| {},
            move |bounds: Bounds<Pixels>, _, window, _cx| {
                for arrow in &arrows {
                    paint_arrow(arrow, bounds.origin, window);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let neighbours: Vec<usize> = selected
            .map(|i| {
                arch.out_of(i)
                    .map(|e| e.to)
                    .chain(arch.into(i).map(|e| e.from))
                    .collect()
            })
            .unwrap_or_default();

        // Change heat tints the boxes when no story lens is active (the lens owns the
        // colour then). Uncommitted work is loud, the branch's commits quiet (ADR 0022);
        // all of it is unreviewed today, so it reads amber.
        let heat = lens.is_none().then(|| self.ws.heat()).flatten();
        let layer = self.ws.change_layer;
        let boxes = arch.order.iter().enumerate().filter_map(|(pos, &index)| {
            let node = &arch.nodes[index];
            let placed = arch.layout.get(&node.id)?;
            let is_selected = selected == Some(index);
            let related = neighbours.contains(&index);
            let touched = lens.as_ref().map_or(0, |l| l.touched[index]);
            let ripple = lens.as_ref().is_some_and(|l| l.ripple[index]);
            let hot = heat.and_then(|h| arch.box_heat(index, h, layer));
            let lit = match &lens {
                Some(_) => touched > 0 || ripple,
                None => selected.is_none() || is_selected || related,
            };
            let (prefix, leaf) = node.label();
            let detail = if touched > 0 {
                format!(
                    "{touched} file{} changed",
                    if touched == 1 { "" } else { "s" }
                )
            } else if ripple {
                "may be affected".to_owned()
            } else if node.group {
                format!("{} projects · {} types", node.members.len(), node.types)
            } else {
                format!("{} types", node.types)
            };
            // Small line: the name's dotted prefix and the size; big line: the name.
            let small = div()
                .flex()
                .justify_between()
                .gap_2()
                .text_xs()
                // Plain faint grey vanishes on a loud tint; lift it there.
                .text_color(rgb(match hot {
                    Some((h, true)) => heat::faint_on(h, FAINT, TEXT),
                    _ => FAINT,
                }))
                .child(div().truncate().child(prefix.unwrap_or("").to_owned()))
                .child(
                    div()
                        .flex_none()
                        .when(touched > 0, |d| d.text_color(rgb(LENS)))
                        .when(ripple, |d| d.text_color(rgb(RIPPLE)))
                        .child(detail),
                );
            let title = div()
                .truncate()
                .text_color(rgb(if node.group && !is_selected && lens.is_none() {
                    MUTED
                } else if lit {
                    TEXT
                } else {
                    MUTED
                }))
                .child(leaf.to_owned());
            Some(
                div()
                    .id(("arch-box", index))
                    .absolute()
                    .left(px(PAD + placed.x))
                    .top(px(PAD + placed.y))
                    .w(px(placed.width))
                    .h(px(placed.height))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px_3()
                    .rounded_md()
                    .bg(rgb({
                        let base = if is_selected || related {
                            BOX_ACTIVE
                        } else if node.group {
                            GROUP_BG
                        } else {
                            PANEL
                        };
                        match hot {
                            _ if touched > 0 => LENS_BG,
                            Some((h, true)) => heat::heat_bg(base, h),
                            Some((h, false)) => heat::quiet_bg(base, h),
                            None => base,
                        }
                    }))
                    .border_1()
                    .border_color(rgb(if touched > 0 {
                        LENS
                    } else if ripple {
                        RIPPLE
                    } else if is_selected {
                        ACCENT
                    } else {
                        match hot {
                            Some((h, true)) => heat::heat_border(h),
                            Some((h, false)) => heat::quiet_border(h),
                            None => DIVIDER,
                        }
                    }))
                    .cursor_pointer()
                    .when(!is_selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
                    .on_click(
                        cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                            // The canvas behind clears the selection; this click is the box's.
                            cx.stop_propagation();
                            this.arch_select(pos);
                            if ev.click_count() >= 2 {
                                this.zoom_in();
                            }
                            cx.notify();
                        }),
                    )
                    .child(small)
                    .child(title),
            )
        });

        let graph = div()
            .relative()
            .flex_none()
            .m_auto()
            .w(px(width))
            .h(px(height))
            .child(lines)
            .children(boxes);
        // Centres the graph. At least the size of the view and never smaller than the graph:
        // the layout engine gives a too tall graph a negative top margin, out of reach of
        // scrolling, if it's centred in the scroll area itself.
        let centred = div()
            .flex()
            .flex_none()
            .min_w_full()
            .min_h_full()
            .child(graph);

        let scroll = div()
            .id("arch-scroll")
            .flex()
            .items_start()
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.ws.arch_scroll)
            .on_scroll(cx.listener(|_this, _ev, _window, cx| cx.notify()))
            // A click on empty canvas clears the selection.
            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                if this.ws.zoom == ZoomLevel::Architecture {
                    this.arch_clear();
                    cx.notify();
                }
            }))
            .child(centred);

        let graph_area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(scroll)
            .children(vertical_scrollbar(&self.ws.arch_scroll, cx))
            .children(horizontal_scrollbar(&self.ws.arch_scroll, cx));
        let middle = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(lens.is_some() || self.ws.zoom == ZoomLevel::Story, |row| {
                row.child(self.story_list(cx))
            })
            .child(graph_area);
        let bar = match (&lens, self.lens_story()) {
            (Some(l), Some(story)) if self.ws.zoom == ZoomLevel::Story => lens_bar(arch, l, &story),
            _ => self.arch_bar(arch, selected, cx),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(middle)
            .child(bar)
            .into_any_element()
    }

    /// The bottom bar: the selected box, what it depends on and what uses it, and the
    /// arrow legend.
    fn arch_bar(
        &self,
        arch: &ArchModel,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = |names: Vec<&str>| {
            if names.is_empty() {
                "nothing".to_owned()
            } else {
                names.join(", ")
            }
        };
        // The selection's details shrink and clip; the legend keeps its width.
        let mut details = div()
            .flex()
            .items_center()
            .gap_3()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap();
        if let Some(i) = selected {
            let node = &arch.nodes[i];
            let uses = list(
                arch.out_of(i)
                    .map(|e| arch.nodes[e.to].name.as_str())
                    .collect(),
            );
            let used_by = list(
                arch.into(i)
                    .map(|e| arch.nodes[e.from].name.as_str())
                    .collect(),
            );
            let place = if node.group {
                node.members
                    .iter()
                    .map(|&m| arch.components.components[m].name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                arch.components.components[node.members[0]].dir.clone()
            };
            details = details
                .child(div().text_color(rgb(TEXT)).child(node.name.clone()))
                .child(div().text_color(rgb(FAINT)).child(place))
                .child(div().text_color(rgb(ACCENT)).child(format!("uses {uses}")))
                .child(
                    div()
                        .text_color(rgb(EDGE_INCOMING))
                        .child(format!("used by {used_by}")),
                );
        } else {
            let projects = arch.components.components.len();
            let hidden = arch.edges.iter().filter(|e| !e.in_overview()).count();
            let summary = format!(
                "{projects} projects · {} dependencies{}{}",
                arch.edges.len(),
                match hidden {
                    0 => String::new(),
                    n => format!(" ({n} implied or from tests: select a box to see them)"),
                },
                match arch.components.ungrouped_types {
                    0 => String::new(),
                    n => format!(" · {n} types outside any project"),
                }
            );
            details = details.child(div().text_color(rgb(MUTED)).child(summary));
        }
        let legend = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .child(legend_item("declared", EDGE_DECLARED, false))
            .child(legend_item("implied (on select)", EDGE_TRANSITIVE, false))
            .child(legend_item("declared, unused", EDGE_UNUSED, true))
            .child(legend_item("undeclared", EDGE_UNDECLARED, false));
        let row = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .text_sm()
            .child(details)
            .when(selected.is_none(), |bar| bar.child(legend));
        // The change spine gets its own slim line above the structural summary, only shown
        // when there is change. It says the uncommitted work first, then the branch
        // (ADR 0022), and opens the Changes list on click.
        let change_line = self
            .ws
            .heat()
            .filter(|h| h.total_lines > 0)
            .map(|h| change_line(h, self.ws.change_layer, cx));
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(DIVIDER))
            .children(change_line)
            .child(row)
            .into_any_element()
    }
}

/// The Level 1 bar's change line: the uncommitted work (loud dot), then the branch (quiet
/// dot), and the keys. Clicking it opens the Changes list.
fn change_line(h: &ChangeHeat, layer: ChangeLayer, cx: &mut Context<ConcedeRoot>) -> AnyElement {
    let sample = Heat {
        changed_lines: h.total_lines,
        unreviewed: true,
    };
    let loud = heat::heat_color(sample);
    let quiet = heat::quiet_border(sample);
    let dot = |color: u32| {
        div()
            .flex_none()
            .w(px(7.0))
            .h(px(7.0))
            .rounded_full()
            .bg(rgb(color))
    };
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let live_files = h.files.iter().filter(|f| f.live_lines > 0).count();
    let live_text = if live_files == 0 {
        "nothing uncommitted".to_owned()
    } else {
        format!(
            "{live_files} file{} uncommitted ({} line{}) across {} component{}",
            plural(live_files),
            h.live_lines,
            plural(h.live_lines as usize),
            h.live_components,
            plural(h.live_components),
        )
    };
    let mut line = div()
        .id("change-line")
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .pt_2()
        .text_sm()
        .cursor_pointer()
        .on_click(cx.listener(|this, _ev, _window, cx| {
            this.toggle_changes();
            cx.notify();
        }))
        .child(dot(loud))
        .child(div().text_color(rgb(loud)).child(live_text));
    if h.layered() {
        line = match layer {
            ChangeLayer::All => line
                .child(div().w(px(8.0)))
                .child(dot(quiet))
                .child(div().text_color(rgb(MUTED)).child(format!(
                    "{}: {} file{} ({} lines) on the branch",
                    h.base_label(),
                    h.files.len(),
                    plural(h.files.len()),
                    h.total_lines,
                )))
                .child(div().text_color(rgb(FAINT)).child("u: uncommitted only")),
            ChangeLayer::Uncommitted => line.child(
                div()
                    .text_color(rgb(FAINT))
                    .child(format!("u: show the branch too ({})", h.base_label())),
            ),
        };
    }
    line.child(div().text_color(rgb(FAINT)).child("g: changes"))
        .into_any_element()
}

/// Level 2's bar: what the story touched and what may feel it.
fn lens_bar(arch: &ArchModel, lens: &Lens, story: &LensStory) -> AnyElement {
    let names = |pick: &dyn Fn(usize) -> bool| {
        let list: Vec<&str> = arch
            .order
            .iter()
            .copied()
            .filter(|&i| pick(i))
            .map(|i| arch.nodes[i].name.as_str())
            .collect();
        if list.is_empty() {
            "nothing".to_owned()
        } else {
            list.join(", ")
        }
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(rgb(DIVIDER))
        .text_sm()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(div().text_color(rgb(TEXT)).child(story.title.clone()))
        .child(
            div()
                .text_color(rgb(LENS))
                .child(format!("touches {}", names(&|i| lens.touched[i] > 0))),
        )
        .child(
            div()
                .text_color(rgb(RIPPLE))
                .child(format!("may affect {}", names(&|i| lens.ripple[i]))),
        )
        .into_any_element()
}

/// One legend entry: a short line sample and its label.
fn legend_item(label: &'static str, color: u32, dashed: bool) -> AnyElement {
    let sample = if dashed {
        div()
            .flex()
            .gap(px(3.0))
            .children((0..3).map(|_| div().w(px(4.0)).h(px(2.0)).bg(rgb(color))))
            .into_any_element()
    } else {
        div()
            .w(px(18.0))
            .h(px(2.0))
            .bg(rgb(color))
            .into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(rgb(FAINT))
        .child(sample)
        .child(label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(id: &str, refs: &[&str], is_test: bool) -> concede_core::Component {
        concede_core::Component {
            id: id.to_owned(),
            name: id.to_owned(),
            dir: id.to_owned(),
            project_file: concede_core::RepoPath::new(format!("{id}/{id}.csproj")).unwrap(),
            declared_refs: refs.iter().map(|r| r.to_string()).collect(),
            type_count: 1,
            is_test,
        }
    }

    fn edge(from: &str, to: &str, status: DepStatus) -> concede_core::ComponentEdge {
        concede_core::ComponentEdge {
            from: from.to_owned(),
            to: to.to_owned(),
            count: 1,
            status,
            implied: false,
        }
    }

    #[test]
    fn scrolls_only_as_far_as_needed() {
        // View of 100 scrolled to 50 (so 50..150), content 300 (max 200).
        assert_eq!(scroll_to_show(50.0, 100.0, 200.0, (60.0, 90.0)), 50.0);
        assert_eq!(scroll_to_show(50.0, 100.0, 200.0, (20.0, 60.0)), 20.0);
        assert_eq!(scroll_to_show(50.0, 100.0, 200.0, (180.0, 220.0)), 120.0);
        assert_eq!(scroll_to_show(50.0, 100.0, 200.0, (290.0, 320.0)), 200.0);
        assert_eq!(scroll_to_show(50.0, 100.0, 200.0, (-10.0, 20.0)), 0.0);
        // Not laid out yet.
        assert_eq!(scroll_to_show(0.0, 0.0, 0.0, (500.0, 600.0)), 0.0);
    }

    #[test]
    fn tests_collapse_into_one_box_and_implied_edges_leave_the_overview() {
        use DepStatus::*;
        let map = ComponentMap {
            components: vec![
                component("Core", &[], false),
                component("Infra", &["Core"], false),
                component("Web", &["Core", "Infra"], false),
                component("UnitTests", &["Core"], true),
                component("WebTests", &["Web"], true),
            ],
            edges: vec![
                edge("Infra", "Core", Declared),
                edge("Web", "Core", Declared),
                edge("Web", "Infra", Declared),
                edge("UnitTests", "Core", Declared),
                edge("WebTests", "Web", Declared),
                edge("WebTests", "Core", Transitive),
            ],
            ungrouped_types: 0,
        };
        let (nodes, node_of) = group_nodes(&map);
        let mut edges = roll_up_edges(&map, &node_of);
        mark_group_edges(&mut edges, &nodes);
        assert_eq!(nodes.len(), 4);
        let tests = nodes.iter().position(|n| n.group).unwrap();
        assert_eq!(nodes[tests].members.len(), 2);
        let find = |from: &str, to: &str| {
            let at = |name: &str| nodes.iter().position(|n| n.name == name).unwrap();
            edges
                .iter()
                .find(|e| e.from == at(from) && e.to == at(to))
                .cloned()
                .unwrap()
        };
        // The two test → Core edges merge; declared wins over transitive.
        assert_eq!(find("Tests", "Core").status, Declared);
        assert_eq!(find("Tests", "Core").count, 2);
        // Web → Core is covered by Web → Infra → Core.
        assert!(find("Web", "Core").implied);
        assert!(!find("Web", "Core").in_overview());
        assert!(find("Web", "Infra").in_overview());
        // Test edges never show in the overview.
        assert!(!find("Tests", "Web").in_overview());
    }

    #[test]
    fn the_lens_counts_touched_files_and_ripples_to_dependents() {
        use DepStatus::*;
        let map = ComponentMap {
            components: vec![
                component("Core", &[], false),
                component("Infra", &["Core"], false),
                component("Web", &["Infra"], false),
                component("Tool", &[], false),
            ],
            edges: vec![
                edge("Infra", "Core", Declared),
                edge("Web", "Infra", Declared),
            ],
            ungrouped_types: 0,
        };
        let arch = ArchModel::build(&CodeMap::default(), map).unwrap();
        let lens = arch.lens(&["Core/Order.cs".to_owned(), "Core/Line.cs".to_owned()]);
        let at = |name: &str| arch.nodes.iter().position(|n| n.name == name).unwrap();
        assert_eq!(lens.touched[at("Core")], 2);
        // Infra uses Core directly, Web through Infra; Tool is unrelated.
        assert!(lens.ripple[at("Infra")] && lens.ripple[at("Web")]);
        assert!(!lens.ripple[at("Tool")] && !lens.ripple[at("Core")]);
    }

    #[test]
    fn arrows_thicken_slowly_with_use_and_cap() {
        let w = |n| arrow_style(DepStatus::Declared, n, Relation::Unrelated).width;
        assert_eq!(w(1), 1.0);
        assert!(w(10) > w(2));
        assert_eq!(w(1_000_000), 3.5);
        // Declared-but-unused is thin and dashed regardless.
        let unused = arrow_style(DepStatus::DeclaredUnused, 0, Relation::Outgoing);
        assert!(unused.dashed);
        assert_eq!(unused.width, 1.0);
    }

    #[test]
    fn undeclared_stays_red_while_others_follow_the_selection() {
        for relation in [Relation::Outgoing, Relation::Incoming, Relation::Unrelated] {
            assert_eq!(
                arrow_style(DepStatus::Undeclared, 3, relation).color,
                EDGE_UNDECLARED
            );
        }
        assert_eq!(
            arrow_style(DepStatus::Declared, 3, Relation::Outgoing).color,
            ACCENT
        );
        assert_eq!(
            arrow_style(DepStatus::Transitive, 3, Relation::Incoming).color,
            EDGE_INCOMING
        );
        assert_eq!(
            arrow_style(DepStatus::Declared, 3, Relation::Unrelated).color,
            EDGE_DIMMED
        );
    }
}
