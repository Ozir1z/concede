//! The architecture level (Level 1, ADR 0015, ADR 0019): the repository's components as
//! boxes with their dependency arrows — the home view when a repository has projects.
//!
//! Everything geometric comes from core: `concede_core::layout` places the boxes and
//! `route_edges` attaches the arrows. This module only turns those coordinates into
//! elements: boxes positioned absolutely, and every arrow painted in one `canvas`
//! underneath them from the same coordinates (no element-bounds round-trip).

use concede_core::{
    CodeMap, ComponentMap, DepStatus, FACT_DEPENDENTS, FACT_DEPENDS_ON, FACT_TYPES, Facts, Layout,
    LayoutNode, LayoutOptions, Route, StructureFacts, layout, route_edges,
};
use gpui::{
    AnyElement, Bounds, Context, Hsla, PathBuilder, Pixels, Point, canvas, div, point, prelude::*,
    px, rgb,
};

use crate::{
    ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, TEXT, centered_message,
    vertical_scrollbar,
};

const BOX_WIDTH: f32 = 196.0;
const BOX_HEIGHT: f32 = 52.0;
/// Space around the laid-out graph inside the scroll area.
const PAD: f32 = 28.0;
const ARROW_LENGTH: f32 = 9.0;
const ARROW_HALF_WIDTH: f32 = 4.5;

// Arrow colours by dependency status, and for the selection's own edges.
const EDGE_DECLARED: u32 = 0x737885;
const EDGE_TRANSITIVE: u32 = 0x585c68;
const EDGE_UNUSED: u32 = 0x5a5a64;
const EDGE_UNDECLARED: u32 = 0xe06c75;
const EDGE_DIMMED: u32 = 0x34343b;
const EDGE_INCOMING: u32 = 0x6fd3b8;
const BOX_ACTIVE: u32 = 0x2c2f3a;

/// Level 1, ready to draw: computed once on the background task with the map.
pub(crate) struct ArchModel {
    pub(crate) components: ComponentMap,
    /// The structure overlay (sizes, degrees), through the fact-provider seam (ADR 0017).
    facts: Facts,
    layout: Layout,
    routes: Vec<Route>,
    /// Component indices in reading order (layer by layer, left to right): the order
    /// `j`/`k` walk.
    pub(crate) order: Vec<usize>,
    /// Each component's Level 3 slice, by component index (zooming in costs nothing).
    pub(crate) structures: Vec<CodeMap>,
}

impl ArchModel {
    /// Lay out the components and precompute each one's structure. `None` when there
    /// are no components (Level 3 is home then).
    pub(crate) fn build(code: &CodeMap, components: ComponentMap) -> Option<Self> {
        if components.components.is_empty() {
            return None;
        }
        let nodes: Vec<LayoutNode> = components
            .components
            .iter()
            .map(|c| LayoutNode {
                id: c.id.clone(),
                width: BOX_WIDTH,
                height: BOX_HEIGHT,
            })
            .collect();
        let edges: Vec<(String, String)> = components
            .edges
            .iter()
            .map(|e| (e.from.clone(), e.to.clone()))
            .collect();
        let opts = LayoutOptions {
            layer_gap: 60.0,
            node_gap: 28.0,
            ..LayoutOptions::default()
        };
        let layout = layout(&nodes, &edges, opts);
        let routes = route_edges(&layout, &edges, opts.orientation);

        let mut order: Vec<usize> = (0..components.components.len()).collect();
        order.sort_by(|&a, &b| {
            let (pa, pb) = (
                layout.get(&components.components[a].id),
                layout.get(&components.components[b].id),
            );
            let key =
                |p: Option<&concede_core::Placed>| p.map_or((usize::MAX, 0.0), |p| (p.layer, p.x));
            let (ka, kb) = (key(pa), key(pb));
            ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
        });

        let structures = components
            .components
            .iter()
            .map(|c| components.structure_of(&c.id, code))
            .collect();
        let facts = Facts::from_providers(&[&StructureFacts::from_components(&components)]);

        Some(Self {
            components,
            facts,
            layout,
            routes,
            order,
            structures,
        })
    }

    /// The component index at reading-order position `pos`.
    pub(crate) fn at(&self, pos: usize) -> Option<usize> {
        self.order.get(pos).copied()
    }

    /// The total drawing size, padding included.
    fn canvas_size(&self) -> (f32, f32) {
        (
            self.layout.width + 2.0 * PAD,
            self.layout.height + 2.0 * PAD,
        )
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

impl ConcedeRoot {
    /// Move the Level 1 selection by `delta` in reading order, and scroll it into view.
    /// With nothing selected, the first move selects the first (or last) component.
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

    /// Select the component at reading-order position `pos` (a click).
    fn arch_select(&mut self, pos: usize) {
        self.ws.arch_selected = Some(pos);
    }

    /// Clear the Level 1 selection: back to the plain overview.
    pub(crate) fn arch_clear(&mut self) {
        self.ws.arch_selected = None;
    }

    /// The selected component's index, if any.
    fn arch_selected_index(&self) -> Option<usize> {
        let pos = self.ws.arch_selected?;
        self.ws.arch()?.at(pos)
    }

    /// Scroll so the selected box is fully visible, using the layout's coordinates and
    /// the viewport measured in the last frame.
    fn arch_reveal(&self) {
        let Some(arch) = self.ws.arch() else { return };
        let Some(component) = self
            .arch_selected_index()
            .map(|i| &arch.components.components[i])
        else {
            return;
        };
        let Some(placed) = arch.layout.get(&component.id) else {
            return;
        };
        let handle = &self.ws.arch_scroll;
        let view_height = f32::from(handle.bounds().size.height);
        if view_height <= 0.0 {
            return;
        }
        let scrolled = -f32::from(handle.offset().y);
        let (top, bottom) = (PAD + placed.y - 16.0, PAD + placed.y + placed.height + 16.0);
        let target = if top < scrolled {
            top
        } else if bottom > scrolled + view_height {
            bottom - view_height
        } else {
            return;
        };
        let max = f32::from(handle.max_offset().y);
        handle.set_offset(point(handle.offset().x, px(-target.clamp(0.0, max))));
    }

    /// Zoom from Level 1 into the selected component's structure (Level 3).
    pub(crate) fn zoom_in(&mut self) {
        let Some(index) = self.arch_selected_index() else {
            return;
        };
        self.ws.component = Some(index);
        self.ws.zoom = crate::workspace::ZoomLevel::Structure;
        self.ws.map_selected = match self.ws.structure() {
            Some(map) if !map.roots.is_empty() => vec![0],
            _ => Vec::new(),
        };
        self.ws.map_scroll.set_offset(point(px(0.0), px(0.0)));
        self.ws.map_reveal.set(true);
        self.primed = false;
    }

    /// Zoom back out to Level 1, on the component we zoomed in from.
    pub(crate) fn zoom_out(&mut self) {
        if self.ws.arch().is_none() {
            return;
        }
        self.ws.zoom = crate::workspace::ZoomLevel::Architecture;
        self.ws.component = None;
        self.arch_reveal();
        self.primed = false;
    }

    /// The architecture view's body: the graph plus a bar describing the selection.
    pub(crate) fn arch_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(arch) = self.ws.arch() else {
            return centered_message("No projects found here.".to_owned());
        };
        let selected = self.arch_selected_index();
        let selected_id = selected.map(|i| arch.components.components[i].id.as_str());

        // Arrows, from the precomputed routes, offset by the padding.
        let arrows: Vec<Arrow> = arch
            .routes
            .iter()
            .filter_map(|route| {
                let edge = arch
                    .components
                    .edges
                    .iter()
                    .find(|e| e.from == route.from && e.to == route.to)?;
                let relation = match selected_id {
                    Some(id) if id == edge.from => Relation::Outgoing,
                    Some(id) if id == edge.to => Relation::Incoming,
                    _ => Relation::Unrelated,
                };
                // Transitive uses are implied by the chain they run through: drawn only
                // for the selected component, to keep the overview readable.
                if edge.status == DepStatus::Transitive && relation == Relation::Unrelated {
                    return None;
                }
                let shift = |(x, y): (f32, f32)| (x + PAD, y + PAD);
                Some(Arrow {
                    start: shift(route.start),
                    waypoints: route.waypoints.iter().copied().map(shift).collect(),
                    end: shift(route.end),
                    forward: route.forward,
                    style: arrow_style(edge.status, edge.count, relation),
                })
            })
            .collect();
        // Selected edges paint last, on top of the faded ones.
        let mut arrows = arrows;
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

        let neighbours: Vec<&str> = selected_id
            .map(|id| {
                arch.components
                    .depends_on(id)
                    .map(|e| e.to.as_str())
                    .chain(arch.components.dependents(id).map(|e| e.from.as_str()))
                    .collect()
            })
            .unwrap_or_default();

        let boxes = arch.order.iter().enumerate().filter_map(|(pos, &index)| {
            let component = &arch.components.components[index];
            let placed = arch.layout.get(&component.id)?;
            let is_selected = selected == Some(index);
            let related = neighbours.contains(&component.id.as_str());
            let value = |key| arch.facts.value(&component.id, key).unwrap_or(0.0) as u32;
            let summary = format!(
                "{} types   →{}  ←{}",
                value(FACT_TYPES),
                value(FACT_DEPENDS_ON),
                value(FACT_DEPENDENTS)
            );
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
                    .gap_1()
                    .px_3()
                    .rounded_md()
                    .bg(rgb(if is_selected || related {
                        BOX_ACTIVE
                    } else {
                        PANEL
                    }))
                    .border_1()
                    .border_color(rgb(if is_selected { ACCENT } else { DIVIDER }))
                    .cursor_pointer()
                    .when(!is_selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
                    .on_click(
                        cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                            this.arch_select(pos);
                            if ev.click_count() >= 2 {
                                this.zoom_in();
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(if selected.is_none() || is_selected || related {
                                TEXT
                            } else {
                                MUTED
                            }))
                            .child(component.name.clone()),
                    )
                    .child(div().text_xs().text_color(rgb(FAINT)).child(summary)),
            )
        });

        let graph = div()
            .relative()
            .flex_none()
            .mx_auto()
            .w(px(width))
            .h(px(height))
            .child(lines)
            .children(boxes);

        let scroll = div()
            .id("arch-scroll")
            .flex()
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.ws.arch_scroll)
            .on_scroll(cx.listener(|_this, _ev, _window, cx| cx.notify()))
            .child(graph);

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
                    .children(vertical_scrollbar(&self.ws.arch_scroll, cx)),
            )
            .child(self.arch_bar(arch, selected))
            .into_any_element()
    }

    /// The bottom bar: the selected component, what it depends on and what uses it,
    /// and the arrow legend.
    fn arch_bar(&self, arch: &ArchModel, selected: Option<usize>) -> AnyElement {
        let name = |id: &str| {
            arch.components
                .component(id)
                .map_or_else(|| id.to_owned(), |c| c.name.clone())
        };
        let list = |names: Vec<String>| {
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
        if let Some(component) = selected.map(|i| &arch.components.components[i]) {
            let uses = list(
                arch.components
                    .depends_on(&component.id)
                    .map(|e| name(&e.to))
                    .collect(),
            );
            let used_by = list(
                arch.components
                    .dependents(&component.id)
                    .map(|e| name(&e.from))
                    .collect(),
            );
            details = details
                .child(div().text_color(rgb(TEXT)).child(component.name.clone()))
                .child(div().text_color(rgb(FAINT)).child(component.dir.clone()))
                .child(div().text_color(rgb(ACCENT)).child(format!("uses {uses}")))
                .child(
                    div()
                        .text_color(rgb(EDGE_INCOMING))
                        .child(format!("used by {used_by}")),
                );
        } else {
            let summary = format!(
                "{} projects · {} dependencies{}",
                arch.components.components.len(),
                arch.components.edges.len(),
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
            .child(legend_item(
                "transitive (on select)",
                EDGE_TRANSITIVE,
                false,
            ))
            .child(legend_item("declared, unused", EDGE_UNUSED, true))
            .child(legend_item("undeclared", EDGE_UNDECLARED, false));
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(rgb(DIVIDER))
            .text_sm()
            .child(details)
            .child(legend)
            .into_any_element()
    }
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
