//! The architecture level (Level 1, ADR 0015, ADR 0019): the repository's components as
//! boxes with their dependency arrows — the home view when a repository has projects.
//!
//! Projects sit in named groups (ADR 0024). The groups come from core
//! (`ComponentMap::groups`) and so does their geometry: `concede_core::flow` wraps the group
//! frames to the width of the view. This module only turns those coordinates into elements:
//! frames and boxes positioned absolutely and, when switched on, the dependency lines
//! painted in one `canvas` between them.

use concede_core::{
    CodeMap, ComponentMap, DepStatus, Flow, FlowOptions, FlowRect, Heat, flow, redundant_edges,
};
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, ElementId, Hsla, PathBuilder, Pixels,
    Point, canvas, div, point, prelude::*, px, rgb,
};

use crate::heat;
use crate::levels::{LENS, LENS_BG, LensStory, RIPPLE};
use crate::map_view::{ChangeHeat, ChangeLayer};
use crate::workspace::ZoomLevel;
use crate::{
    ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, ROW_SELECTED, TEXT,
    centered_message, horizontal_scrollbar, vertical_scrollbar,
};

/// How long a box glows after change lands in it (`live`).
const PULSE: std::time::Duration = std::time::Duration::from_millis(1400);

/// The width the map is laid out for before the view has been measured.
const FALLBACK_WIDTH: f32 = 1200.0;
const FLOW: FlowOptions = FlowOptions {
    min_frame_width: 230.0,
    box_height: 44.0,
    box_gap: 5.0,
    frame_pad: 12.0,
    title_height: 30.0,
    frame_gap: 14.0,
};
/// Space around the laid-out groups inside the scroll area.
const PAD: f32 = 18.0;
/// The details panel beside the map.
const DETAILS_WIDTH: f32 = 320.0;
/// Space kept around a box scrolled into view.
const REVEAL_GAP: f32 = 16.0;
const ARROW_LENGTH: f32 = 9.0;
const ARROW_HALF_WIDTH: f32 = 4.5;
/// How far apart the two arrows of a two-way dependency run.
const TWO_WAY_GAP: f32 = 5.0;

// Arrow colours by dependency status, and for the selection's own edges.
const EDGE_DECLARED: u32 = 0x737885;
const EDGE_TRANSITIVE: u32 = 0x585c68;
const EDGE_UNUSED: u32 = 0x5a5a64;
const EDGE_UNDECLARED: u32 = 0xe06c75;
const EDGE_DIMMED: u32 = 0x34343b;
const EDGE_INCOMING: u32 = 0x6fd3b8;
const ROW_BG: u32 = 0x2a2a30;
const ROW_BORDER: u32 = 0x3d3d46;
/// Secondary text that must stay readable: uninvolved projects, tags, headings.
const QUIET_TEXT: u32 = 0xb4b4bc;

/// One box on Level 1: a project, or a group of projects (all the tests).
pub(crate) struct ArchNode {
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
    /// Declared references are the structure.
    fn structural(&self) -> bool {
        matches!(self.status, DepStatus::Declared | DepStatus::DeclaredUnused)
    }

    /// A use the project file doesn't declare. Tests may use anything.
    fn is_problem(&self) -> bool {
        self.status == DepStatus::Undeclared && !self.from_group
    }

    /// Drawn in the plain overview: the declared skeleton, and every undeclared use.
    fn in_overview(&self) -> bool {
        !self.from_group
            && (self.status == DepStatus::Undeclared || (self.structural() && !self.implied))
    }
}

/// A story seen on Level 1 (Level 2): files touched per box, and the ripple.
pub(crate) struct Lens {
    /// Per box: changed lines (or files, see `lines`) the story has in it.
    pub(crate) touched: Vec<u32>,
    pub(crate) ripple: Vec<bool>,
    /// `touched` counts lines (a recorded story), not files (an example).
    pub(crate) lines: bool,
}

/// A named group of boxes, drawn as one frame.
struct ArchGroup {
    title: String,
    /// Node indices.
    nodes: Vec<usize>,
    /// How many of its nodes "show only this task" hides.
    hidden: usize,
}

/// Level 1, ready to draw: computed once on the background task with the map.
pub(crate) struct ArchModel {
    pub(crate) components: ComponentMap,
    pub(crate) nodes: Vec<ArchNode>,
    edges: Vec<ArchEdge>,
    groups: Vec<ArchGroup>,
    /// Per node, the name its row shows (core's `short_names`).
    labels: Vec<String>,
    /// Node indices in reading order (group by group): the order `j`/`k` walk.
    pub(crate) order: Vec<usize>,
    /// Each node's Level 3 slice, by node index (zooming in costs nothing).
    pub(crate) structures: Vec<CodeMap>,
}

impl ArchModel {
    /// Group the components into boxes and frames, and precompute each box's structure.
    /// `None` when there are no components (Level 3 is home then).
    pub(crate) fn build(code: &CodeMap, components: ComponentMap) -> Option<Self> {
        if components.components.is_empty() {
            return None;
        }
        let (nodes, node_of) = group_nodes(&components);
        let mut edges = roll_up_edges(&components, &node_of);
        mark_group_edges(&mut edges, &nodes);

        let core_groups = components.groups();
        let short = components.short_names(&core_groups);
        let labels = nodes
            .iter()
            .map(|n| match (n.group, n.members.len()) {
                // The card already says "Tests".
                (true, 1) => "1 project".to_owned(),
                (true, count) => format!("{count} projects"),
                (false, _) => short
                    .get(&components.components[n.members[0]].id)
                    .unwrap_or(&n.name)
                    .clone(),
            })
            .collect();
        let groups: Vec<ArchGroup> = core_groups
            .iter()
            .map(|g| {
                let mut members: Vec<usize> = g
                    .members
                    .iter()
                    .filter_map(|id| components.components.iter().position(|c| c.id == *id))
                    .map(|c| node_of[c])
                    .collect();
                // The tests all stand for one box.
                members.dedup();
                ArchGroup {
                    title: g.name.clone(),
                    nodes: members,
                    hidden: 0,
                }
            })
            .collect();
        let order = groups.iter().flat_map(|g| g.nodes.clone()).collect();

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
            groups,
            labels,
            order,
            structures,
        })
    }

    /// The node index at reading-order position `pos`.
    pub(crate) fn at(&self, pos: usize) -> Option<usize> {
        self.order.get(pos).copied()
    }

    /// The groups with only the nodes that are `shown`; groups left empty drop out.
    fn shown_groups(&self, shown: &[bool]) -> Vec<ArchGroup> {
        self.groups
            .iter()
            .map(|g| {
                let nodes: Vec<usize> = g.nodes.iter().copied().filter(|&n| shown[n]).collect();
                ArchGroup {
                    title: g.title.clone(),
                    hidden: g.nodes.len() - nodes.len(),
                    nodes,
                }
            })
            .filter(|g| !g.nodes.is_empty())
            .collect()
    }

    /// The frames and boxes of `groups`, wrapped to `width`.
    fn flow(groups: &[ArchGroup], width: f32) -> Flow {
        let sizes: Vec<usize> = groups.iter().map(|g| g.nodes.len()).collect();
        flow(&sizes, width, FLOW)
    }

    /// Each node's box in the `flow` of `groups`, by node index; `None` when not shown.
    fn rects(&self, groups: &[ArchGroup], flow: &Flow) -> Vec<Option<FlowRect>> {
        let mut rects = vec![None; self.nodes.len()];
        for (group, boxes) in groups.iter().zip(&flow.boxes) {
            for (&node, rect) in group.nodes.iter().zip(boxes) {
                rects[node] = Some(*rect);
            }
        }
        rects
    }

    /// A small picture of the map for the portfolio card, scaled to fit.
    pub(crate) fn thumbnail(&self) -> AnyElement {
        const W: f32 = 306.0;
        const H: f32 = 120.0;
        let flow = Self::flow(&self.groups, FALLBACK_WIDTH);
        let scale = (W / flow.width.max(1.0))
            .min(H / flow.height.max(1.0))
            .min(0.5);
        let (dx, dy) = (
            (W - flow.width * scale) / 2.0,
            (H - flow.height * scale) / 2.0,
        );
        // Frames first, so their boxes land on top.
        let blocks: Vec<(FlowRect, u32)> = flow
            .frames
            .iter()
            .map(|r| (*r, PANEL))
            .chain(flow.boxes.iter().flatten().map(|r| (*r, ROW_BORDER)))
            .collect();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                for (r, color) in &blocks {
                    let at = Bounds::new(
                        point(
                            bounds.origin.x + px(dx + r.x * scale),
                            bounds.origin.y + px(dy + r.y * scale),
                        ),
                        gpui::size(px(r.width * scale), px(r.height * scale)),
                    );
                    window.paint_quad(gpui::fill(at, rgb(*color)));
                    window.paint_quad(gpui::outline(at, rgb(DIVIDER), gpui::BorderStyle::Solid));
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

    /// The box that owns a repo-relative file, if a project does.
    pub(crate) fn node_of_path(&self, path: &str) -> Option<usize> {
        let owner = self.components.owner_of(path)?;
        let c = self
            .components
            .components
            .iter()
            .position(|c| c.id == owner.id)?;
        self.nodes.iter().position(|n| n.members.contains(&c))
    }

    /// The story lens over these boxes: how many of the story's changed lines each box
    /// owns (`spans`, where they are now), or without them how many of its `files`; and
    /// which boxes depend directly on a touched one: the ripple. Only one step (ADR 0029):
    /// through others, nearly everything depends on a core project, so the mark said
    /// little. Undeclared uses don't carry it; they are often just two types with one name.
    pub(crate) fn lens(&self, files: &[String], spans: Option<&concede_core::ChangeSet>) -> Lens {
        let mut touched = vec![0u32; self.nodes.len()];
        match spans {
            Some(spans) => {
                for span in &spans.spans {
                    if let Some(n) = self.node_of_path(span.path.as_str()) {
                        touched[n] += span.lines.end - span.lines.start + 1;
                    }
                }
            }
            None => {
                for file in files {
                    if let Some(n) = self.node_of_path(file) {
                        touched[n] += 1;
                    }
                }
            }
        }
        let mut ripple = vec![false; self.nodes.len()];
        for at in (0..touched.len()).filter(|&i| touched[i] > 0) {
            for e in self.into(at).filter(|e| !e.is_problem()) {
                ripple[e.from] |= touched[e.from] == 0;
            }
        }
        Lens {
            touched,
            ripple,
            lines: spans.is_some(),
        }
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

    /// Per node, how it relates to `selected` ([`RowRelation::None`] without one).
    fn relations(&self, selected: Option<usize>) -> Vec<RowRelation> {
        let mut out = vec![RowRelation::None; self.nodes.len()];
        let Some(selected) = selected else {
            return out;
        };
        // Undeclared first, so any real dependency overwrites it.
        for e in self.out_of(selected).filter(|e| e.is_problem()) {
            out[e.to] = RowRelation::Undeclared;
        }
        for e in self.into(selected).filter(|e| e.is_problem()) {
            out[e.from] = RowRelation::Undeclared;
        }
        for e in self.out_of(selected).filter(|e| !e.is_problem()) {
            out[e.to] = RowRelation::UsedByIt;
        }
        for e in self.into(selected).filter(|e| !e.is_problem()) {
            out[e.from] = match out[e.from] {
                RowRelation::UsedByIt => RowRelation::Both,
                _ => RowRelation::DependsOnIt,
            };
        }
        out
    }

    /// Per node, how many projects it uses without declaring them.
    fn undeclared(&self) -> Vec<usize> {
        let mut out = vec![0; self.nodes.len()];
        for e in &self.edges {
            if e.is_problem() {
                out[e.from] += 1;
            }
        }
        out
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

/// How a row relates to the selected project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowRelation {
    None,
    UsedByIt,
    DependsOnIt,
    Both,
    /// Only undeclared uses, either way: often just two types with one name.
    Undeclared,
}

impl RowRelation {
    /// The row's tag and its colour.
    fn tag(self) -> Option<(&'static str, u32)> {
        match self {
            RowRelation::None => None,
            RowRelation::UsedByIt => Some(("used by it", EDGE_INCOMING)),
            RowRelation::DependsOnIt => Some(("depends on it", EDGE_INCOMING)),
            RowRelation::Both => Some(("both ways", EDGE_INCOMING)),
            RowRelation::Undeclared => Some(("undeclared", EDGE_UNDECLARED)),
        }
    }
}

/// One arrow to paint, in canvas coordinates.
struct Arrow {
    start: (f32, f32),
    end: (f32, f32),
    style: ArrowStyle,
}

/// The line from box `a` to box `b`: along the line through their centres (moved aside by
/// `nudge`), from edge to edge. `None` when they coincide.
fn line_between(a: &FlowRect, b: &FlowRect, nudge: f32) -> Option<((f32, f32), (f32, f32))> {
    let centre = |r: &FlowRect| (r.x + r.width / 2.0, r.y + r.height / 2.0);
    let ((ax, ay), (bx, by)) = (centre(a), centre(b));
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx.hypot(dy);
    if length < 1.0 {
        return None;
    }
    // How far along the line (0..1) a box's edge is, from its centre.
    let edge = |r: &FlowRect| {
        let along = |half: f32, d: f32| if d == 0.0 { f32::MAX } else { half / d.abs() };
        along(r.width / 2.0, dx).min(along(r.height / 2.0, dy))
    };
    let (from, to) = (edge(a), 1.0 - edge(b));
    let (nx, ny) = (-dy / length * nudge, dx / length * nudge);
    let at = |t: f32| (ax + dx * t + nx, ay + dy * t + ny);
    Some((at(from), at(to)))
}

/// Paint one straight arrow whose tip touches the target box. `origin` is the canvas's
/// window position.
fn paint_arrow(arrow: &Arrow, origin: Point<Pixels>, window: &mut gpui::Window) {
    let at = |(x, y): (f32, f32)| point(origin.x + px(x), origin.y + px(y));
    let ((sx, sy), (ex, ey)) = (arrow.start, arrow.end);
    let length = (ex - sx).hypot(ey - sy).max(1.0);
    let (ux, uy) = ((ex - sx) / length, (ey - sy) / length);
    let (bx, by) = (ex - ux * ARROW_LENGTH, ey - uy * ARROW_LENGTH);

    let mut line = PathBuilder::stroke(px(arrow.style.width));
    if arrow.style.dashed {
        line = line.dash_array(&[px(4.0), px(4.0)]);
    }
    line.move_to(at((sx, sy)));
    line.line_to(at((bx, by)));
    let color = Hsla::from(rgb(arrow.style.color));
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }

    let (wx, wy) = (-uy * ARROW_HALF_WIDTH, ux * ARROW_HALF_WIDTH);
    let mut head = PathBuilder::fill();
    head.move_to(at((ex, ey)));
    head.line_to(at((bx + wx, by + wy)));
    head.line_to(at((bx - wx, by - wy)));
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
        let shown = self.arch_shown(arch);
        let positions = || (0..arch.order.len()).filter(|&pos| shown[arch.order[pos]]);
        let next = match (self.ws.arch_selected, delta < 0) {
            (Some(at), false) => positions().find(|&pos| pos > at),
            (Some(at), true) => positions().rfind(|&pos| pos < at),
            (None, false) => positions().next(),
            (None, true) => positions().next_back(),
        };
        // Already on the first or last: stay.
        if next.is_none() {
            return;
        }
        self.ws.arch_selected = next;
        self.arch_reveal();
    }

    /// Which nodes the map shows: all, or under "show only this task" the ones the story
    /// touches or may affect (Level 2), else the changed ones (Level 1). What isn't known
    /// yet hides nothing.
    fn arch_shown(&self, arch: &ArchModel) -> Vec<bool> {
        let all = vec![true; arch.nodes.len()];
        if !self.ws.task_only {
            return all;
        }
        if self.ws.zoom == ZoomLevel::Story {
            return self.lens_story().map_or(all, |story| {
                let lens = arch.lens(&story.files, story.spans.as_deref());
                (0..arch.nodes.len())
                    .map(|i| lens.touched[i] > 0 || lens.ripple[i])
                    .collect()
            });
        }
        self.ws.heat().map_or(all, |heat| {
            (0..arch.nodes.len())
                .map(|i| arch.box_heat(i, heat, self.ws.change_layer).is_some())
                .collect()
        })
    }

    /// `t`: show only what the task involves, or every project again.
    pub(crate) fn toggle_task(&mut self) {
        if !matches!(self.ws.zoom, ZoomLevel::Architecture | ZoomLevel::Story) {
            return;
        }
        self.ws.task_only = !self.ws.task_only;
        self.ws.arch_scroll.set_offset(point(px(0.0), px(0.0)));
        self.arch_reveal();
        self.primed = false;
    }

    /// The button for [`Self::toggle_task`], in the level bar of the levels it works on.
    pub(crate) fn task_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let arch = self.ws.arch()?;
        let label = match (self.ws.zoom, self.ws.task_only) {
            (ZoomLevel::Architecture | ZoomLevel::Story, true) => {
                format!("Show all {} projects", arch.components.components.len())
            }
            (ZoomLevel::Architecture, false) => "Show only changed".to_owned(),
            (ZoomLevel::Story, false) => "Show only this story".to_owned(),
            _ => return None,
        };
        Some(
            div()
                .id("task-only")
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_3()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(rgb(if self.ws.task_only {
                    ACCENT
                } else {
                    ROW_BORDER
                }))
                .when(self.ws.task_only, |d| d.bg(rgb(ROW_SELECTED)))
                .text_sm()
                .text_color(rgb(TEXT))
                .cursor_pointer()
                .hover(|s| s.border_color(rgb(ACCENT)))
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                    this.toggle_task();
                    cx.notify();
                }))
                .child(label)
                .child(div().text_xs().text_color(rgb(QUIET_TEXT)).child("t"))
                .into_any_element(),
        )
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

    /// The width to lay the map out for: the view's, as measured in the last frame.
    fn arch_width(&self) -> f32 {
        let view = f32::from(self.ws.arch_scroll.bounds().size.width);
        let view = if view > 0.0 { view } else { FALLBACK_WIDTH };
        view - 2.0 * PAD
    }

    /// Scroll so the selected box is fully visible, using the layout's coordinates and
    /// the viewport measured in the last frame.
    fn arch_reveal(&self) {
        let Some(arch) = self.ws.arch() else { return };
        let Some(index) = self.arch_selected_index() else {
            return;
        };
        let groups = arch.shown_groups(&self.arch_shown(arch));
        let flow = ArchModel::flow(&groups, self.arch_width());
        let Some(placed) = arch.rects(&groups, &flow)[index] else {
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
        self.ws.lens_nodes = None;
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
        self.ws.lens_nodes = None;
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
            .then(|| {
                self.lens_story()
                    .map(|s| arch.lens(&s.files, s.spans.as_deref()))
            })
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

        // Laid out here because it follows the view's width; pure arithmetic, microseconds.
        let width = self.arch_width();
        let groups = arch.shown_groups(&self.arch_shown(arch));
        let flow = ArchModel::flow(&groups, width);
        let rects = arch.rects(&groups, &flow);
        let nothing_shown = groups.is_empty().then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .child(centered_message(
                    "No project is involved. Press t to show all of them.".to_owned(),
                ))
        });
        // The layout uses the last frame's width: draw again when this one differs.
        let entity = cx.entity();
        let measure = canvas(
            move |bounds: Bounds<Pixels>, window, _cx| {
                if (f32::from(bounds.size.width) - 2.0 * PAD - width).abs() > 0.5 {
                    window.on_next_frame(move |window, cx| {
                        entity.update(cx, |_, cx| cx.notify());
                        // And once more: the scrollbar draws from the last frame's content.
                        window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        // The overview draws the skeleton; a selection adds all of its own edges.
        let relation = |e: &ArchEdge| match selected {
            Some(i) if i == e.from => Relation::Outgoing,
            Some(i) if i == e.to => Relation::Incoming,
            _ => Relation::Unrelated,
        };
        let lines = self.ws.arch_lines.then(|| {
            let mut arrows: Vec<Arrow> = arch
                .edges
                .iter()
                .filter(|e| {
                    e.in_overview()
                        || relation(e) != Relation::Unrelated
                        // The lens adds direct, non-implied arrows into what the story
                        // touched (a test project's, say).
                        || (in_ripple(e)
                            && !e.implied
                            && lens.as_ref().is_some_and(|l| l.touched[e.to] > 0))
                })
                .filter_map(|e| {
                    // The two arrows of a cycle run side by side: each is nudged to its
                    // own right, so they end up on opposite sides.
                    let two_way = arch.edges.iter().any(|b| b.from == e.to && b.to == e.from);
                    let nudge = if two_way { TWO_WAY_GAP } else { 0.0 };
                    let (start, end) = line_between(&rects[e.from]?, &rects[e.to]?, nudge)?;
                    let mut style = arrow_style(e.status, e.count, relation(e));
                    if let Some(l) = lens.as_ref().filter(|_| in_ripple(e)) {
                        style.color = if l.touched[e.to] > 0 { LENS } else { RIPPLE };
                    }
                    Some(Arrow {
                        start: (start.0 + PAD, start.1 + PAD),
                        end: (end.0 + PAD, end.1 + PAD),
                        style,
                    })
                })
                .collect();
            // Selected edges paint last, on top of the faded ones.
            arrows.sort_by_key(|a| a.style.color != EDGE_DIMMED);
            canvas(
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
            .size_full()
        });

        let frames = groups.iter().zip(&flow.frames).map(|(group, frame)| {
            div()
                .absolute()
                .left(px(PAD + frame.x))
                .top(px(PAD + frame.y))
                .w(px(frame.width))
                .h(px(frame.height))
                .rounded(px(10.0))
                .bg(rgb(PANEL))
                .px(px(FLOW.frame_pad))
                .pt(px(FLOW.frame_pad - 2.0))
                .text_size(px(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(group.title.clone()),
                        )
                        .when(group.hidden > 0, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::NORMAL)
                                    .text_color(rgb(QUIET_TEXT))
                                    .child(format!("{} not involved", group.hidden)),
                            )
                        }),
                )
        });
        // Marked always, so hiding the lines never hides a problem (ADR 0024).
        let undeclared = arch.undeclared();
        let relations = arch.relations(selected);

        // Change heat tints the boxes when no story lens is active (the lens owns the
        // colour then). Uncommitted work is loud, the branch's commits quiet (ADR 0022);
        // all of it is unreviewed today, so it reads amber.
        let heat = lens.is_none().then(|| self.ws.heat()).flatten();
        let layer = self.ws.change_layer;
        // Agents of the newest run, as dots on the projects they read or changed (ADR 0027).
        let team_touches = self
            .team
            .run()
            .map(|run| crate::team_view::touches(run, arch, self.team.focus()))
            .unwrap_or_default();
        // What the agent saw: blue where it read, red where the change reaches code it
        // never opened (ADR 0024). Always shown, like undeclared dependencies.
        let sight = self.ws.sight.as_ref();
        let boxes = arch.order.iter().enumerate().filter_map(|(pos, &index)| {
            let placed = rects[index]?;
            let blind = sight
                .and_then(|s| s.box_blind.get(index).copied())
                .unwrap_or(0);
            let read = sight.is_some_and(|s| s.box_read.get(index).copied().unwrap_or(false));
            let is_selected = selected == Some(index);
            let relation = relations[index].tag();
            let touched = lens.as_ref().map_or(0, |l| l.touched[index]);
            let ripple = lens.as_ref().is_some_and(|l| l.ripple[index]);
            let hot = heat.and_then(|h| arch.box_heat(index, h, layer));
            let involved =
                is_selected || relation.is_some() || touched > 0 || ripple || hot.is_some();
            // One tag: the lens's when it is on, then the relation to the selection, then
            // what changed.
            let lens_lines = lens.as_ref().is_some_and(|l| l.lines);
            let (tag, tag_color) = if touched > 0 {
                let s = if touched == 1 { "" } else { "s" };
                let unit = if lens_lines { "line" } else { "file" };
                (format!("{touched} {unit}{s} changed"), LENS)
            } else if ripple {
                ("may be affected".to_owned(), QUIET_TEXT)
            } else if let Some((relation, color)) = relation {
                (relation.to_owned(), color)
            } else {
                match hot {
                    Some((h, true)) => ("changed".to_owned(), heat::heat_color(h)),
                    Some((_, false)) => ("on branch".to_owned(), QUIET_TEXT),
                    None => (String::new(), QUIET_TEXT),
                }
            };
            let loud = touched > 0 || matches!(hot, Some((_, true)));
            let border = if touched > 0 {
                LENS
            } else if ripple {
                RIPPLE
            } else {
                match hot {
                    Some((h, true)) => heat::heat_color(h),
                    _ if is_selected => ACCENT,
                    Some((h, false)) => heat::quiet_border(h),
                    None => ROW_BORDER,
                }
            };
            let background = if is_selected {
                ROW_SELECTED
            } else if touched > 0 {
                LENS_BG
            } else {
                match hot {
                    Some((h, true)) => heat::heat_bg(ROW_BG, h),
                    Some((h, false)) => heat::quiet_bg(ROW_BG, h),
                    None => ROW_BG,
                }
            };
            // Where change just landed (`live`): the box lights up and fades back.
            let pulse = hot.and_then(|(h, _)| {
                arch.nodes[index]
                    .members
                    .iter()
                    .filter_map(|&m| self.ws.pulses.get(&arch.components.components[m].id))
                    .max()
                    .map(|&seq| (seq, h))
            });
            let row = div()
                .id(("arch-box", index))
                .absolute()
                .left(px(PAD + placed.x))
                .top(px(PAD + placed.y))
                .w(px(placed.width))
                .h(px(placed.height))
                .flex()
                .items_center()
                .gap_2()
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(rgb(background))
                .border_color(rgb(border))
                .text_size(px(14.0))
                .text_color(rgb(if involved { TEXT } else { QUIET_TEXT }))
                .cursor_pointer()
                .when(!loud, |d| d.border_1())
                .when(loud, |d| d.border_2())
                .when(!is_selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
                .on_click(
                    cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                        // The canvas behind clears the selection; this click is the row's.
                        cx.stop_propagation();
                        this.arch_select(pos);
                        if ev.click_count() >= 2 {
                            this.zoom_in();
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(arch.labels[index].clone()),
                )
                .when(undeclared[index] > 0, |d| d.child(undeclared_dot()))
                .when(read && blind == 0, |d| d.child(read_ring()))
                .when(blind > 0, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(crate::sight::BLIND_COLOR))
                            .text_xs()
                            .text_color(rgb(crate::sight::BLIND_COLOR))
                            .child(format!("{blind} unread")),
                    )
                })
                .children(
                    team_touches
                        .get(index)
                        .and_then(|t| crate::team_view::touch_dots(t)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(if is_selected { TEXT } else { tag_color }))
                        .child(tag),
                );
            Some(match pulse {
                Some((seq, h)) => row
                    .with_animation(
                        ElementId::NamedInteger(format!("arch-pulse-{seq}").into(), index as u64),
                        // Squared: the glow holds a moment, then fades.
                        Animation::new(PULSE).with_easing(|t| t * t),
                        move |row, delta| row.bg(rgb(heat::pulse_bg(background, h, 1.0 - delta))),
                    )
                    .into_any_element(),
                None => row.into_any_element(),
            })
        });

        let graph = div()
            .relative()
            .flex_none()
            .w(px(flow.width + 2.0 * PAD))
            .h(px(flow.height + 2.0 * PAD))
            .children(frames)
            .children(lines)
            .children(boxes);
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
            .child(graph);

        let graph_area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(measure)
            .child(scroll)
            .children(nothing_shown)
            .children(vertical_scrollbar(&self.ws.arch_scroll, cx))
            .children(horizontal_scrollbar(&self.ws.arch_scroll, cx));
        let middle = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(lens.is_some() || self.ws.zoom == ZoomLevel::Story, |row| {
                row.child(self.story_list(cx))
            })
            .child(graph_area)
            .when(self.ws.zoom == ZoomLevel::Architecture, |row| {
                row.child(self.arch_details(arch, selected, cx))
            });
        let bar = match (&lens, self.lens_story()) {
            (Some(l), Some(story)) if self.ws.zoom == ZoomLevel::Story => lens_bar(arch, l, &story),
            _ => self.arch_bar(arch, cx),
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

    /// The panel beside the map: what the selected project is, and what it uses and is
    /// used by.
    fn arch_details(
        &self,
        arch: &ArchModel,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = div()
            .id("arch-details")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(DETAILS_WIDTH))
            .min_h_0()
            .p(px(20.0))
            .gap(px(14.0))
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(DIVIDER))
            .text_size(px(14.0))
            .overflow_y_scroll();
        let title = |text: String| {
            div()
                .flex_none()
                .text_size(px(18.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(text)
        };
        let Some(index) = selected else {
            return panel
                .child(title("Nothing selected".to_owned()))
                .child(
                    div().text_color(rgb(QUIET_TEXT)).child(
                        "Click a project, or press j, to see what it uses and what uses it.",
                    ),
                )
                .into_any_element();
        };
        let node = &arch.nodes[index];

        let hot = self
            .ws
            .heat()
            .and_then(|h| arch.box_heat(index, h, self.ws.change_layer));
        let (state, state_color) = match hot {
            Some((h, loud)) => (
                format!(
                    "{} line{} {}",
                    h.changed_lines,
                    if h.changed_lines == 1 { "" } else { "s" },
                    if loud {
                        "changed, uncommitted"
                    } else {
                        "changed on this branch"
                    },
                ),
                if loud {
                    heat::heat_color(h)
                } else {
                    QUIET_TEXT
                },
            ),
            None => ("not changed".to_owned(), QUIET_TEXT),
        };
        let place = match (node.group, node.members.len()) {
            (true, 1) => "1 test project".to_owned(),
            (true, n) => format!("{n} test projects"),
            (false, _) => arch.components.components[node.members[0]].dir.clone(),
        };

        // Undeclared uses get their own list below.
        let (problems, uses): (Vec<&ArchEdge>, Vec<&ArchEdge>) =
            arch.out_of(index).partition(|e| e.is_problem());
        let (problem_users, users): (Vec<&ArchEdge>, Vec<&ArchEdge>) =
            arch.into(index).partition(|e| e.is_problem());
        let to = |edges: Vec<&ArchEdge>| edges.iter().map(|e| e.to).collect::<Vec<usize>>();
        let from = |edges: Vec<&ArchEdge>| edges.iter().map(|e| e.from).collect::<Vec<usize>>();

        let section = |id: &'static str, heading: AnyElement, list: Vec<usize>| {
            let mut rows: Vec<AnyElement> = Vec::new();
            for n in list {
                let Some(pos) = arch.order.iter().position(|&o| o == n) else {
                    continue;
                };
                rows.push(
                    div()
                        .id((id, n))
                        .truncate()
                        .text_color(rgb(TEXT))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _window, cx| {
                            this.arch_select(pos);
                            this.arch_reveal();
                            cx.notify();
                        }))
                        .child(arch.nodes[n].name.clone())
                        .into_any_element(),
                );
            }
            let none = rows.is_empty().then(|| div().child("nothing"));
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .text_color(rgb(QUIET_TEXT))
                .child(heading)
                .children(none)
                .children(rows)
        };
        let uses = section("uses", div().child("Uses").into_any_element(), to(uses));
        let used_by = section(
            "used-by",
            div().child("Used by").into_any_element(),
            from(users),
        );
        let problem = |id, heading: &'static str, list: Vec<usize>| {
            (!list.is_empty()).then(|| {
                let heading = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(undeclared_dot())
                    .child(heading)
                    .into_any_element();
                section(id, heading, list)
            })
        };
        let undeclared = problem("undeclared", "Uses, undeclared", to(problems));
        let undeclared_users = problem("undeclared-by", "Used by, undeclared", from(problem_users));
        let note = (undeclared.is_some() || undeclared_users.is_some()).then(|| {
            div()
                .flex_none()
                .text_xs()
                .text_color(rgb(QUIET_TEXT))
                .child("Undeclared uses are matched by type name, so they can be two types with one name.")
        });
        let members: Vec<AnyElement> = node
            .members
            .iter()
            .filter(|_| node.group)
            .map(|&m| {
                div()
                    .truncate()
                    .text_color(rgb(TEXT))
                    .child(arch.components.components[m].name.clone())
                    .into_any_element()
            })
            .collect();

        panel
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_1()
                    .child(title(node.name.clone()))
                    .child(div().text_color(rgb(QUIET_TEXT)).child(format!(
                        "{place}, {} type{}",
                        node.types,
                        if node.types == 1 { "" } else { "s" }
                    ))),
            )
            .child(div().flex_none().text_color(rgb(state_color)).child(state))
            .when(!members.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap_1()
                        .children(members),
                )
            })
            .child(uses)
            .child(used_by)
            .children(undeclared)
            .children(undeclared_users)
            .children(note)
            .into_any_element()
    }

    /// The bottom bar: what is on the map, and the arrow legend when lines are on.
    fn arch_bar(&self, arch: &ArchModel, cx: &mut Context<Self>) -> AnyElement {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let projects = arch.components.components.len();
        let groups = arch.groups.len();
        let undeclared = arch.undeclared().iter().filter(|&&n| n > 0).count();
        let summary = format!(
            "{projects} project{}, {groups} group{}{}",
            plural(projects),
            plural(groups),
            match arch.components.ungrouped_types {
                0 => String::new(),
                n => format!(", {n} types outside any project"),
            }
        );
        let details = div()
            .flex()
            .items_center()
            .gap(px(22.0))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(rgb(QUIET_TEXT))
            .child(summary)
            .when(undeclared > 0, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(undeclared_dot())
                        .child(format!(
                            "{undeclared} project{} with undeclared uses",
                            plural(undeclared)
                        )),
                )
            })
            .child(div().text_color(rgb(FAINT)).child(format!(
                "d: {} lines",
                if self.ws.arch_lines { "hide" } else { "show" }
            )));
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
            .when(self.ws.arch_lines, |bar| bar.child(legend));
        // The change spine gets its own slim line above the structural summary, only shown
        // when there is change. It says the uncommitted work first, then the branch
        // (ADR 0022), and opens the Changes list on click.
        let change_line = self
            .ws
            .heat()
            .filter(|h| h.total_lines > 0)
            .map(|h| change_line(h, self.ws.change_layer, cx));
        let sight_line = self.ws.sight.as_ref().map(sight_line);
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(DIVIDER))
            .children(change_line)
            .children(sight_line)
            .child(row)
            .into_any_element()
    }
}

/// The Level 1 bar's line on what the agent saw: files it read (blue), and the affected
/// types it never opened (red). "No recorded read": a shell command leaves none.
fn sight_line(sight: &crate::sight::Sight) -> AnyElement {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let read = sight.read_files();
    let blind = sight.blind.len();
    let mut line = div()
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .pt_1()
        .text_sm()
        .child(read_ring())
        .child(
            div()
                .text_color(rgb(crate::sight::READ_COLOR))
                .child(format!(
                    "the agent read {read} file{} it didn't change",
                    plural(read)
                )),
        );
    line = if blind == 0 {
        line.child(
            div()
                .text_color(rgb(MUTED))
                .child("· it opened everything the change affects"),
        )
    } else {
        let names: Vec<&str> = sight
            .blind
            .iter()
            .take(3)
            .map(|b| b.name.as_str())
            .collect();
        let more = blind.saturating_sub(names.len());
        line.child(
            div()
                .text_color(rgb(crate::sight::BLIND_COLOR))
                .child(format!(
                    "· {blind} affected type{} with no recorded read: {}{}",
                    plural(blind),
                    names.join(", "),
                    if more > 0 {
                        format!(" +{more}")
                    } else {
                        String::new()
                    }
                )),
        )
    };
    line.into_any_element()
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

/// Marks a project with undeclared uses; the bottom bar and the details panel name it.
/// A project where the agent read code without changing it: a quiet blue ring.
fn read_ring() -> gpui::Div {
    div()
        .flex_none()
        .w(px(8.0))
        .h(px(8.0))
        .rounded_full()
        .border_1()
        .border_color(rgb(crate::sight::READ_COLOR))
}

fn undeclared_dot() -> gpui::Div {
    div()
        .flex_none()
        .w(px(7.0))
        .h(px(7.0))
        .rounded_full()
        .bg(rgb(EDGE_UNDECLARED))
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
            is_runnable: false,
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
    fn boxes_follow_the_groups_in_reading_order() {
        let map = ComponentMap {
            components: vec![
                component("Core", &[], false),
                component("UnitTests", &[], true),
                component("Web", &["Core"], false),
            ],
            edges: vec![edge("Web", "Core", DepStatus::Declared)],
            ungrouped_types: 0,
        };
        let arch = ArchModel::build(&CodeMap::default(), map).unwrap();
        let titles: Vec<_> = arch.groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Apps", "Shared", "Tests"]);
        let names: Vec<_> = arch
            .order
            .iter()
            .map(|&i| arch.nodes[i].name.as_str())
            .collect();
        assert_eq!(names, ["Web", "Core", "Tests"]);
        let rects = |shown: &[bool]| {
            let groups = arch.shown_groups(shown);
            arch.rects(&groups, &ArchModel::flow(&groups, 800.0))
        };
        assert!(rects(&[true; 3]).iter().all(Option::is_some));
        // Hiding all but one node leaves one group.
        let only = arch.order[1];
        let shown: Vec<bool> = (0..3).map(|i| i == only).collect();
        assert_eq!(arch.shown_groups(&shown).len(), 1);
        assert_eq!(rects(&shown).iter().flatten().count(), 1);
    }

    #[test]
    fn rows_say_how_they_relate_to_the_selection() {
        use DepStatus::*;
        let map = ComponentMap {
            components: vec![
                component("Core", &[], false),
                component("Infra", &[], false),
                component("Tool", &[], false),
                component("Web", &[], false),
            ],
            edges: vec![
                edge("Infra", "Core", Declared),
                edge("Web", "Infra", Declared),
                // Undeclared never makes a relation read "both ways".
                edge("Core", "Infra", Undeclared),
                edge("Core", "Tool", Undeclared),
            ],
            ungrouped_types: 0,
        };
        let arch = ArchModel::build(&CodeMap::default(), map).unwrap();
        let at = |name: &str| arch.nodes.iter().position(|n| n.name == name).unwrap();
        let relations = arch.relations(Some(at("Infra")));
        assert_eq!(relations[at("Core")], RowRelation::UsedByIt);
        assert_eq!(relations[at("Web")], RowRelation::DependsOnIt);
        assert_eq!(relations[at("Tool")], RowRelation::None);
        assert_eq!(
            arch.relations(Some(at("Web")))[at("Infra")],
            RowRelation::UsedByIt
        );
        assert_eq!(
            arch.relations(Some(at("Tool")))[at("Core")],
            RowRelation::Undeclared
        );
        assert_eq!(arch.undeclared()[at("Core")], 2);
    }

    #[test]
    fn lines_run_between_box_edges() {
        let at = |x, y| FlowRect {
            x,
            y,
            width: 100.0,
            height: 50.0,
        };
        // Side by side: from the right edge to the left edge.
        assert_eq!(
            line_between(&at(0.0, 0.0), &at(200.0, 0.0), 0.0),
            Some(((100.0, 25.0), (200.0, 25.0)))
        );
        // Stacked: from the bottom edge to the top edge.
        assert_eq!(
            line_between(&at(0.0, 0.0), &at(0.0, 100.0), 0.0),
            Some(((50.0, 50.0), (50.0, 100.0)))
        );
        assert_eq!(line_between(&at(0.0, 0.0), &at(0.0, 0.0), 0.0), None);
    }

    #[test]
    fn the_lens_counts_touched_files_and_ripples_to_direct_dependents() {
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
                edge("Tool", "Core", Undeclared),
            ],
            ungrouped_types: 0,
        };
        let arch = ArchModel::build(&CodeMap::default(), map).unwrap();
        let lens = arch.lens(
            &["Core/Order.cs".to_owned(), "Core/Line.cs".to_owned()],
            None,
        );
        assert!(!lens.lines);
        let at = |name: &str| arch.nodes.iter().position(|n| n.name == name).unwrap();
        assert_eq!(lens.touched[at("Core")], 2);
        // Infra uses Core directly; Web only through Infra; Tool is unrelated.
        assert!(lens.ripple[at("Infra")]);
        assert!(!lens.ripple[at("Web")], "one step only");
        assert!(!lens.ripple[at("Tool")] && !lens.ripple[at("Core")]);
        // With the story's lines, it counts lines.
        let line = |path: &str, a, b| {
            (
                concede_core::RepoPath::new(path).unwrap(),
                concede_core::LineRange::new(a, b).unwrap(),
                false,
            )
        };
        let spans = concede_core::ChangeSet::from_story_lines(
            None,
            [line("Core/Order.cs", 3, 5), line("Core/Line.cs", 9, 9)],
        );
        let lens = arch.lens(&[], Some(&spans));
        assert!(lens.lines);
        assert_eq!(lens.touched[at("Core")], 4);
        assert!(lens.ripple[at("Infra")]);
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
