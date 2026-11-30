//! A deterministic layered graph layout (ADR 0018, 0019).
//!
//! A small Sugiyama-style engine: it places boxes of caller-supplied sizes into layers so
//! that directed edges mostly point one way, orders the boxes within each layer to reduce
//! crossings, and assigns coordinates. It is **pure geometry** — no GPUI, no colours — so
//! the architecture level uses it now and the whiteboard and Mermaid rendering reuse it
//! later. Being deterministic matters: the same graph always lays out the same way, so a
//! board stored in the repo has a stable picture.
//!
//! Edge direction: `from → to` reads as "`from` depends on `to`", and the default
//! top-down orientation puts `from` in a shallower layer than `to`, so dependency arrows
//! point downward. Cycles can't be layered, so back-edges are broken deterministically for
//! layering (they're still returned to the caller to draw).

use std::collections::BTreeMap;

/// How layers stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Layers stack top to bottom; `from → to` points downward.
    TopDown,
    /// Layers stack left to right; `from → to` points rightward.
    LeftRight,
}

/// A box to place: a stable id and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutNode {
    pub id: String,
    pub width: f32,
    pub height: f32,
}

/// Spacing and orientation for a layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    pub orientation: Orientation,
    /// Gap between adjacent layers (along the stacking axis).
    pub layer_gap: f32,
    /// Gap between adjacent nodes within a layer (across the stacking axis).
    pub node_gap: f32,
    /// Move each source (a node nothing points to) down to just above its nearest
    /// target, instead of leaving every source in the first layer. Shortens the edges of
    /// small entry points that only use something deep (a client SDK using the
    /// contracts).
    pub sink_sources: bool,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            orientation: Orientation::TopDown,
            layer_gap: 64.0,
            node_gap: 28.0,
            sink_sources: false,
        }
    }
}

/// A placed box: its top-left corner and size, in a coordinate space starting at `(0, 0)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Which layer the node landed in (0 = first).
    pub layer: usize,
}

/// The result of a layout: every node placed, the waypoints of edges that span several
/// layers, and the overall size.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub nodes: Vec<Placed>,
    /// One entry per edge that crosses intermediate layers, sorted by (`from`, `to`).
    pub edges: Vec<EdgePath>,
    pub width: f32,
    pub height: f32,
}

/// The lane an edge takes through the layers between its ends, so it passes between
/// boxes instead of through them.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePath {
    pub from: String,
    pub to: String,
    /// Points in `from` → `to` order: for each intermediate layer, where the lane enters
    /// and leaves that layer's band (same cross position, so the lane runs straight
    /// through the band).
    pub waypoints: Vec<(f32, f32)>,
}

impl Layout {
    /// The placement of a node by id.
    pub fn get(&self, id: &str) -> Option<&Placed> {
        self.nodes.iter().find(|p| p.id == id)
    }

    /// The waypoints of edge `from → to` (empty when it joins adjacent layers).
    pub fn waypoints(&self, from: &str, to: &str) -> &[(f32, f32)] {
        self.edges
            .iter()
            .find(|e| e.from == from && e.to == to)
            .map_or(&[], |e| e.waypoints.as_slice())
    }
}

/// Cross-axis size of the virtual node that holds an edge's lane in a layer it crosses.
const LANE_WIDTH: f32 = 6.0;

/// Where one edge's line attaches to its two boxes, in the layout's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub from: String,
    pub to: String,
    /// The attachment point on `from`'s box.
    pub start: (f32, f32),
    /// The attachment point on `to`'s box (where an arrowhead goes).
    pub end: (f32, f32),
    /// The lane through intermediate layers, from [`Layout::waypoints`].
    pub waypoints: Vec<(f32, f32)>,
    /// `true` when `to` sits in a later layer (the usual direction); `false` for an edge
    /// pointing back or sideways, e.g. one that closed a cycle. A sideways edge (both ends
    /// in one layer) attaches to the far side of both boxes.
    pub forward: bool,
}

/// Which side of a box a line attaches to, relative to the layer direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    /// Facing the previous layer (top, or left).
    Near,
    /// Facing the next layer (bottom, or right).
    Far,
}

/// One line end waiting for a slot on a box side: the other end's cross-axis position,
/// the other end's id, the edge index, and whether this is the edge's start.
type PortEnd<'a> = (f32, &'a str, usize, bool);

/// An edge to route: its two boxes, whether it points forward, and its lane.
type RouteEnds<'a> = (&'a Placed, &'a Placed, bool, &'a [(f32, f32)]);

/// Attach each edge to its boxes. A forward edge leaves `from` on the side facing the next
/// layer and enters `to` on the side facing back; a backward edge does the reverse. Where
/// several lines share one side of a box they are spread evenly along it, ordered by where
/// their other end is, so they fan out instead of crossing at the box. Edges with unknown
/// ids and self-loops are skipped. Deterministic, like [`layout`].
pub fn route_edges(
    layout: &Layout,
    edges: &[(String, String)],
    orientation: Orientation,
) -> Vec<Route> {
    // The cross-axis centre of a box: where along a layer it sits.
    let cross = |p: &Placed| match orientation {
        Orientation::TopDown => p.x + p.width / 2.0,
        Orientation::LeftRight => p.y + p.height / 2.0,
    };

    // Each edge's two ends and lane, before the ports are spread.
    let ends: Vec<RouteEnds> = edges
        .iter()
        .filter(|(f, t)| f != t)
        .filter_map(|(f, t)| {
            let (from, to) = (layout.get(f)?, layout.get(t)?);
            Some((from, to, to.layer > from.layer, layout.waypoints(f, t)))
        })
        .collect();
    let point_cross = |p: (f32, f32)| match orientation {
        Orientation::TopDown => p.0,
        Orientation::LeftRight => p.1,
    };

    // Group the ends by (box, side).
    let mut ports: BTreeMap<(&str, Side), Vec<PortEnd>> = BTreeMap::new();
    for (i, &(from, to, forward, lane)) in ends.iter().enumerate() {
        // Same-layer edges (possible with `layout_with`) leave and enter on the far side,
        // so they can be drawn as a U below the layer instead of through the boxes.
        let (out_side, in_side) = if forward {
            (Side::Far, Side::Near)
        } else if from.layer == to.layer {
            (Side::Far, Side::Far)
        } else {
            (Side::Near, Side::Far)
        };
        // Order ports by where the line heads next: its lane if it has one.
        let toward_to = lane.first().map_or(cross(to), |&p| point_cross(p));
        let toward_from = lane.last().map_or(cross(from), |&p| point_cross(p));
        ports
            .entry((from.id.as_str(), out_side))
            .or_default()
            .push((toward_to, to.id.as_str(), i, true));
        ports.entry((to.id.as_str(), in_side)).or_default().push((
            toward_from,
            from.id.as_str(),
            i,
            false,
        ));
    }

    let mut starts = vec![(0.0, 0.0); ends.len()];
    let mut finishes = vec![(0.0, 0.0); ends.len()];
    for ((id, side), mut list) in ports {
        let Some(node) = layout.get(id) else { continue };
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)).then(a.2.cmp(&b.2)));
        let k = list.len() as f32;
        for (slot, &(_, _, edge, is_start)) in list.iter().enumerate() {
            let t = (slot as f32 + 1.0) / (k + 1.0);
            let point = match (orientation, side) {
                (Orientation::TopDown, Side::Near) => (node.x + node.width * t, node.y),
                (Orientation::TopDown, Side::Far) => {
                    (node.x + node.width * t, node.y + node.height)
                }
                (Orientation::LeftRight, Side::Near) => (node.x, node.y + node.height * t),
                (Orientation::LeftRight, Side::Far) => {
                    (node.x + node.width, node.y + node.height * t)
                }
            };
            if is_start {
                starts[edge] = point;
            } else {
                finishes[edge] = point;
            }
        }
    }

    ends.iter()
        .enumerate()
        .map(|(i, &(from, to, forward, lane))| Route {
            from: from.id.clone(),
            to: to.id.clone(),
            start: starts[i],
            end: finishes[i],
            waypoints: lane.to_vec(),
            forward,
        })
        .collect()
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

/// How many ordering sweeps to run; the graphs here are small, so a few passes suffice to
/// settle the within-layer order.
const SWEEPS: usize = 4;

/// Lay `nodes` out given directed `edges` (ids referring to the nodes; edges to unknown
/// ids are ignored). Deterministic: nodes are processed in id order and every tie is
/// broken by id.
pub fn layout(nodes: &[LayoutNode], edges: &[(String, String)], opts: LayoutOptions) -> Layout {
    layout_with(nodes, edges, edges, opts)
}

/// Like [`layout`], but only `layering` decides which layer each node sits in; every edge
/// in `edges` still gets a lane. Use it when some edges carry the structure (declared
/// references) and others only need drawing (implied or undeclared uses): those then
/// can't pull boxes out of their structural layer. An edge between two nodes of the same
/// layer gets no lane and doesn't affect ordering.
pub fn layout_with(
    nodes: &[LayoutNode],
    edges: &[(String, String)],
    layering: &[(String, String)],
    opts: LayoutOptions,
) -> Layout {
    if nodes.is_empty() {
        return Layout::default();
    }

    // Index nodes by id, in a stable (sorted) order.
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by(|&a, &b| nodes[a].id.cmp(&nodes[b].id));
    let index: BTreeMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(rank, &orig)| (nodes[orig].id.as_str(), rank))
        .collect();
    // `n[rank]` is the node for a given rank (rank = stable index used throughout).
    let n: Vec<&LayoutNode> = order.iter().map(|&orig| &nodes[orig]).collect();

    // Edges as rank pairs, deduped, self-loops dropped.
    let ranks = |list: &[(String, String)]| {
        let mut e: Vec<(usize, usize)> = list
            .iter()
            .filter_map(|(f, t)| Some((*index.get(f.as_str())?, *index.get(t.as_str())?)))
            .filter(|(f, t)| f != t)
            .collect();
        e.sort_unstable();
        e.dedup();
        e
    };
    let e = ranks(edges);

    let real = n.len();
    let mut layers_of = assign_layers(real, &ranks(layering), opts.sink_sources);
    let num_layers = layers_of.iter().copied().max().map_or(0, |m| m + 1);

    // Split edges that span several layers into chains through virtual "lane" nodes, one
    // per layer crossed, so ordering can steer them between boxes. Every ordering edge
    // then joins adjacent layers. A back edge (from a deeper layer) gets its chain built
    // top-down and its waypoints reversed afterwards. Lane ranks come after the real ones.
    let lane_node = LayoutNode {
        id: String::new(),
        width: LANE_WIDTH,
        height: LANE_WIDTH,
    };
    let mut segments: Vec<(usize, usize)> = Vec::new();
    // Per edge with lanes: (from rank, to rank, lane ranks top-down, reversed).
    let mut chains: Vec<(usize, usize, Vec<usize>, bool)> = Vec::new();
    for &(f, t) in &e {
        if layers_of[f] == layers_of[t] {
            continue;
        }
        let reversed = layers_of[f] > layers_of[t];
        let (a, b) = if reversed { (t, f) } else { (f, t) };
        if layers_of[b] <= layers_of[a] + 1 {
            segments.push((a, b));
            continue;
        }
        let mut lanes = Vec::new();
        let mut prev = a;
        for layer in layers_of[a] + 1..layers_of[b] {
            let rank = layers_of.len();
            layers_of.push(layer);
            segments.push((prev, rank));
            lanes.push(rank);
            prev = rank;
        }
        segments.push((prev, b));
        chains.push((f, t, lanes, reversed));
    }
    let all: Vec<&LayoutNode> = n
        .iter()
        .copied()
        .chain(std::iter::repeat_n(&lane_node, layers_of.len() - real))
        .collect();

    // Group ranks by layer, each layer's initial order by rank (= id order, lanes last).
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (rank, &layer) in layers_of.iter().enumerate() {
        layers[layer].push(rank);
    }

    order_layers(&mut layers, &layers_of, &segments);
    let (mut out, lanes_at) = place(&all, real, &layers, opts);

    let mut paths: Vec<EdgePath> = chains
        .into_iter()
        .map(|(f, t, lanes, reversed)| {
            let mut waypoints: Vec<(f32, f32)> = lanes
                .iter()
                .flat_map(|&rank| {
                    let (cross, band_start, band_end) = lanes_at[rank - real];
                    match opts.orientation {
                        Orientation::TopDown => [(cross, band_start), (cross, band_end)],
                        Orientation::LeftRight => [(band_start, cross), (band_end, cross)],
                    }
                })
                .collect();
            if reversed {
                waypoints.reverse();
            }
            EdgePath {
                from: n[f].id.clone(),
                to: n[t].id.clone(),
                waypoints,
            }
        })
        .collect();
    paths.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
    out.edges = paths;
    out
}

/// Assign each node to a layer by longest path, after breaking cycles. Layer 0 holds the
/// nodes nothing points to; a node sits one below the deepest node that points to it.
fn assign_layers(count: usize, edges: &[(usize, usize)], sink_sources: bool) -> Vec<usize> {
    let acyclic = break_cycles(count, edges);

    // Kahn's algorithm in rank order gives a deterministic topological order; longest-path
    // layering relaxes along it.
    let mut indegree = vec![0usize; count];
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(f, t) in &acyclic {
        indegree[t] += 1;
        out[f].push(t);
    }
    let mut layer = vec![0usize; count];
    let mut queue: Vec<usize> = (0..count).filter(|&v| indegree[v] == 0).collect();
    let mut head = 0;
    while head < queue.len() {
        let u = queue[head];
        head += 1;
        for &v in &out[u] {
            layer[v] = layer[v].max(layer[u] + 1);
            indegree[v] -= 1;
            if indegree[v] == 0 {
                queue.push(v);
            }
        }
    }
    if sink_sources {
        // Sources are exactly the nodes nothing points to; each moves to one above its
        // shallowest target. Their targets keep their layers, so no edge flips.
        let mut has_pred = vec![false; count];
        for &(_, t) in &acyclic {
            has_pred[t] = true;
        }
        for v in (0..count).filter(|&v| !has_pred[v]) {
            if let Some(nearest) = out[v].iter().map(|&t| layer[t]).min() {
                layer[v] = nearest.saturating_sub(1);
            }
        }
        // If every source in the first layer moved, close the gap at the top.
        let top = layer.iter().copied().min().unwrap_or(0);
        layer.iter_mut().for_each(|l| *l -= top);
    }
    layer
}

/// Return the edges with cycle-causing back-edges removed. A DFS in rank order classifies
/// an edge to a node currently on the stack as a back-edge; dropping those makes the graph
/// acyclic for layering, deterministically.
fn break_cycles(count: usize, edges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(f, t) in edges {
        out[f].push(t);
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        White,
        Gray,
        Black,
    }
    let mut mark = vec![Mark::White; count];
    let mut back: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
    // Iterative DFS so deep graphs don't overflow the stack. `stack` holds (node, next
    // child index); a node is pushed Gray and popped Black.
    for start in 0..count {
        if mark[start] != Mark::White {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        mark[start] = Mark::Gray;
        while let Some(&mut (u, ref mut i)) = stack.last_mut() {
            if *i < out[u].len() {
                let v = out[u][*i];
                *i += 1;
                match mark[v] {
                    Mark::White => {
                        mark[v] = Mark::Gray;
                        stack.push((v, 0));
                    }
                    Mark::Gray => {
                        back.insert((u, v));
                    }
                    Mark::Black => {}
                }
            } else {
                mark[u] = Mark::Black;
                stack.pop();
            }
        }
    }
    edges
        .iter()
        .copied()
        .filter(|p| !back.contains(p))
        .collect()
}

/// Reorder nodes within each layer to reduce edge crossings, using a barycenter heuristic
/// (a node moves toward the average position of its neighbours in the adjacent layer),
/// alternating down and up sweeps. Ties keep the current order, which started by id.
fn order_layers(layers: &mut [Vec<usize>], layer_of: &[usize], edges: &[(usize, usize)]) {
    if layers.len() < 2 {
        return;
    }
    // Neighbours in the layer above (preds) and below (succs) for each node.
    let count = layer_of.len();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(f, t) in edges {
        if layer_of[f] + 1 == layer_of[t] {
            succs[f].push(t);
            preds[t].push(f);
        } else if layer_of[t] + 1 == layer_of[f] {
            // A back-edge drawn across one layer; treat it symmetrically so ordering
            // still accounts for it.
            succs[t].push(f);
            preds[f].push(t);
        }
    }

    for sweep in 0..SWEEPS {
        let down = sweep % 2 == 0;
        let range: Vec<usize> = if down {
            (1..layers.len()).collect()
        } else {
            (0..layers.len() - 1).rev().collect()
        };
        for li in range {
            // Position of each node in the adjacent (already-ordered) layer.
            let adj = if down { li - 1 } else { li + 1 };
            let mut pos = vec![0f32; layer_of.len()];
            for (p, &node) in layers[adj].iter().enumerate() {
                pos[node] = p as f32;
            }
            let neighbours = if down { &preds } else { &succs };
            // Barycenter per node; nodes with no neighbours keep their current slot.
            let mut keyed: Vec<(f32, usize, usize)> = layers[li]
                .iter()
                .enumerate()
                .map(|(slot, &node)| {
                    let ns = &neighbours[node];
                    let bary = if ns.is_empty() {
                        slot as f32
                    } else {
                        ns.iter().map(|&m| pos[m]).sum::<f32>() / ns.len() as f32
                    };
                    (bary, slot, node)
                })
                .collect();
            // Sort by barycenter; ties fall back to the previous slot (stable intent),
            // then id-order rank (`node`) for full determinism.
            keyed.sort_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.1.cmp(&b.1))
                    .then(a.2.cmp(&b.2))
            });
            layers[li] = keyed.into_iter().map(|(_, _, node)| node).collect();
        }
    }
}

/// Assign coordinates. Each layer is a row (top-down) or column (left-to-right); within a
/// layer, nodes are packed along the cross axis and the whole layer is centred, so the
/// picture is tidy and symmetric.
///
/// Ranks from `real` on are lane nodes: they take a narrow slot (with a narrower gap) and
/// come back as `(cross centre, band start, band end)` instead of as placed boxes.
fn place(
    nodes: &[&LayoutNode],
    real: usize,
    layers: &[Vec<usize>],
    opts: LayoutOptions,
) -> (Layout, Vec<(f32, f32, f32)>) {
    let top_down = opts.orientation == Orientation::TopDown;
    // Along-axis size of a node: height when stacking top-down, width when left-right.
    let main = |r: usize| {
        if top_down {
            nodes[r].height
        } else {
            nodes[r].width
        }
    };
    let cross = |r: usize| {
        if top_down {
            nodes[r].width
        } else {
            nodes[r].height
        }
    };

    // The gap between neighbours in a layer: full between boxes, narrow next to a lane.
    let gap = |a: usize, b: usize| {
        if a >= real || b >= real {
            opts.node_gap * 0.4
        } else {
            opts.node_gap
        }
    };
    // Cross-axis length of each layer, and the maximum (the diagram's cross size).
    let cross_len = |layer: &[usize]| -> f32 {
        let sum: f32 = layer.iter().map(|&r| cross(r)).sum();
        let gaps: f32 = layer.windows(2).map(|w| gap(w[0], w[1])).sum();
        sum + gaps
    };
    let diagram_cross = layers.iter().map(|l| cross_len(l)).fold(0.0f32, f32::max);

    let mut placed = Vec::new();
    let mut lanes = vec![(0.0, 0.0, 0.0); nodes.len() - real];
    let mut main_cursor = 0.0f32;
    for (li, layer) in layers.iter().enumerate() {
        // The band's depth comes from its boxes; lanes just run through it.
        let layer_main = layer
            .iter()
            .filter(|&&r| r < real)
            .map(|&r| main(r))
            .fold(0.0f32, f32::max);
        // Centre this layer along the cross axis.
        let mut cross_cursor = (diagram_cross - cross_len(layer)) / 2.0;
        for (slot, &r) in layer.iter().enumerate() {
            let next_gap = layer.get(slot + 1).map_or(0.0, |&next| gap(r, next));
            if r >= real {
                lanes[r - real] = (
                    cross_cursor + cross(r) / 2.0,
                    main_cursor,
                    main_cursor + layer_main,
                );
                cross_cursor += cross(r) + next_gap;
                continue;
            }
            // Centre each node on its layer's main-axis band.
            let main_pos = main_cursor + (layer_main - main(r)) / 2.0;
            let (x, y) = if top_down {
                (cross_cursor, main_pos)
            } else {
                (main_pos, cross_cursor)
            };
            placed.push(Placed {
                id: nodes[r].id.clone(),
                x,
                y,
                width: nodes[r].width,
                height: nodes[r].height,
                layer: li,
            });
            cross_cursor += cross(r) + next_gap;
        }
        main_cursor += layer_main + opts.layer_gap;
    }
    // Sort placements by id so the output order is stable regardless of layering.
    placed.sort_by(|a, b| a.id.cmp(&b.id));

    let total_main = (main_cursor - opts.layer_gap).max(0.0);
    let (width, height) = if top_down {
        (diagram_cross, total_main)
    } else {
        (total_main, diagram_cross)
    };
    (
        Layout {
            nodes: placed,
            edges: Vec::new(),
            width,
            height,
        },
        lanes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str) -> LayoutNode {
        LayoutNode {
            id: id.to_owned(),
            width: 100.0,
            height: 40.0,
        }
    }

    fn edge(a: &str, b: &str) -> (String, String) {
        (a.to_owned(), b.to_owned())
    }

    fn layer_of(layout: &Layout, id: &str) -> usize {
        layout.get(id).unwrap().layer
    }

    #[test]
    fn chain_stacks_in_order() {
        let nodes = [node("a"), node("b"), node("c")];
        let edges = [edge("a", "b"), edge("b", "c")];
        let out = layout(&nodes, &edges, LayoutOptions::default());
        assert_eq!(layer_of(&out, "a"), 0);
        assert_eq!(layer_of(&out, "b"), 1);
        assert_eq!(layer_of(&out, "c"), 2);
        // Top-down: deeper layers have larger y.
        assert!(out.get("a").unwrap().y < out.get("b").unwrap().y);
        assert!(out.get("b").unwrap().y < out.get("c").unwrap().y);
    }

    #[test]
    fn diamond_shares_a_middle_layer() {
        let nodes = [node("a"), node("b"), node("c"), node("d")];
        let edges = [
            edge("a", "b"),
            edge("a", "c"),
            edge("b", "d"),
            edge("c", "d"),
        ];
        let out = layout(&nodes, &edges, LayoutOptions::default());
        assert_eq!(layer_of(&out, "a"), 0);
        assert_eq!(layer_of(&out, "b"), 1);
        assert_eq!(layer_of(&out, "c"), 1);
        assert_eq!(layer_of(&out, "d"), 2);
        // b and c don't overlap on the x axis.
        let (b, c) = (out.get("b").unwrap(), out.get("c").unwrap());
        assert!(b.x + b.width <= c.x || c.x + c.width <= b.x);
    }

    #[test]
    fn longest_path_pushes_shared_dependency_down() {
        // web → infra → core, web → core: core must sit below infra (longest path), not
        // beside it.
        let nodes = [node("web"), node("infra"), node("core")];
        let edges = [
            edge("web", "infra"),
            edge("web", "core"),
            edge("infra", "core"),
        ];
        let out = layout(&nodes, &edges, LayoutOptions::default());
        assert_eq!(layer_of(&out, "web"), 0);
        assert_eq!(layer_of(&out, "infra"), 1);
        assert_eq!(layer_of(&out, "core"), 2);
    }

    #[test]
    fn cycles_do_not_hang_and_still_layer() {
        let nodes = [node("a"), node("b"), node("c")];
        let edges = [edge("a", "b"), edge("b", "c"), edge("c", "a")];
        let out = layout(&nodes, &edges, LayoutOptions::default());
        // Three distinct layers after one back-edge is broken.
        let layers: std::collections::BTreeSet<usize> = ["a", "b", "c"]
            .iter()
            .map(|id| layer_of(&out, id))
            .collect();
        assert_eq!(layers.len(), 3);
    }

    #[test]
    fn left_right_swaps_the_axes() {
        let nodes = [node("a"), node("b")];
        let edges = [edge("a", "b")];
        let out = layout(
            &nodes,
            &edges,
            LayoutOptions {
                orientation: Orientation::LeftRight,
                ..LayoutOptions::default()
            },
        );
        // a → b now runs left to right.
        assert!(out.get("a").unwrap().x < out.get("b").unwrap().x);
        assert_eq!(out.get("a").unwrap().y, out.get("b").unwrap().y);
    }

    #[test]
    fn unknown_edge_endpoints_are_ignored() {
        let nodes = [node("a"), node("b")];
        let edges = [edge("a", "ghost"), edge("a", "b")];
        let out = layout(&nodes, &edges, LayoutOptions::default());
        assert_eq!(layer_of(&out, "a"), 0);
        assert_eq!(layer_of(&out, "b"), 1);
        assert_eq!(out.nodes.len(), 2);
    }

    #[test]
    fn is_deterministic() {
        let nodes = [node("a"), node("b"), node("c"), node("d")];
        let edges = [edge("a", "c"), edge("b", "c"), edge("c", "d")];
        let first = layout(&nodes, &edges, LayoutOptions::default());
        let second = layout(&nodes, &edges, LayoutOptions::default());
        assert_eq!(first, second);
    }

    #[test]
    fn empty_input_is_empty() {
        let out = layout(&[], &[], LayoutOptions::default());
        assert_eq!(out, Layout::default());
    }

    #[test]
    fn routes_attach_to_facing_sides_and_fan_out() {
        let nodes = vec![
            LayoutNode {
                id: "a".into(),
                width: 100.0,
                height: 40.0,
            },
            LayoutNode {
                id: "b".into(),
                width: 100.0,
                height: 40.0,
            },
            LayoutNode {
                id: "c".into(),
                width: 100.0,
                height: 40.0,
            },
        ];
        let edges = vec![
            ("a".to_owned(), "b".to_owned()),
            ("a".to_owned(), "c".to_owned()),
            ("c".to_owned(), "a".to_owned()), // closes a cycle: drawn backwards
            ("a".to_owned(), "missing".to_owned()),
        ];
        let opts = LayoutOptions::default();
        let placed = layout(&nodes, &edges, opts);
        let routes = route_edges(&placed, &edges, opts.orientation);
        assert_eq!(routes.len(), 3);
        let a = placed.get("a").unwrap();
        let route = |f: &str, t: &str| routes.iter().find(|r| r.from == f && r.to == t).unwrap();
        let (ab, ac) = (route("a", "b"), route("a", "c"));
        // Forward edges leave a's bottom and enter their target's top.
        assert!(ab.forward && ac.forward);
        assert_eq!(ab.start.1, a.y + a.height);
        assert_eq!(ab.end.1, placed.get("b").unwrap().y);
        // Two lines out of a's bottom are spread apart, ordered like their targets.
        let (bx, cx) = (placed.get("b").unwrap().x, placed.get("c").unwrap().x);
        assert_ne!(ab.start.0, ac.start.0);
        assert_eq!(ab.start.0 < ac.start.0, bx < cx);
        // The back edge leaves c's top and enters a's bottom.
        let ca = route("c", "a");
        assert!(!ca.forward);
        assert_eq!(ca.start.1, placed.get("c").unwrap().y);
        assert_eq!(ca.end.1, a.y + a.height);
        // Deterministic.
        assert_eq!(routes, route_edges(&placed, &edges, opts.orientation));
    }

    #[test]
    fn long_edges_get_lanes_between_the_boxes() {
        // a → b → c → d, plus a → d skipping two layers.
        let nodes: Vec<LayoutNode> = ["a", "b", "c", "d"].iter().map(|id| node(id)).collect();
        let edges: Vec<(String, String)> = [("a", "b"), ("b", "c"), ("c", "d"), ("a", "d")]
            .iter()
            .map(|(f, t)| (f.to_string(), t.to_string()))
            .collect();
        let opts = LayoutOptions::default();
        let placed = layout(&nodes, &edges, opts);
        // Only real nodes are placed; only the long edge has a lane.
        assert_eq!(placed.nodes.len(), 4);
        assert_eq!(placed.edges.len(), 1);
        let lane = placed.waypoints("a", "d");
        assert_eq!(lane.len(), 4); // enter + leave, for layers 1 and 2
        // The lane runs beside b and c, not through them.
        for (box_id, (x, _)) in [("b", lane[0]), ("c", lane[2])] {
            let p = placed.get(box_id).unwrap();
            assert!(x < p.x || x > p.x + p.width, "lane crosses {box_id}");
        }
        // Waypoints go downward, through each band top to bottom.
        assert!(lane.windows(2).all(|w| w[0].1 <= w[1].1));
        assert_eq!(lane[0].1, placed.get("b").unwrap().y);
        // Routes carry the lane.
        let routes = route_edges(&placed, &edges, opts.orientation);
        let ad = routes
            .iter()
            .find(|r| r.from == "a" && r.to == "d")
            .unwrap();
        assert_eq!(ad.waypoints, lane);
        assert!(placed.waypoints("a", "b").is_empty());
    }

    #[test]
    fn only_layering_edges_decide_layers() {
        // Structure: a → b → c. Extra edges: c → a (would close a cycle) and b ↔ d where
        // d sits beside b. Neither may move a box out of its structural layer.
        let nodes: Vec<LayoutNode> = ["a", "b", "c", "d"].iter().map(|id| node(id)).collect();
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(f, t)| (f.to_string(), t.to_string()))
                .collect()
        };
        let structure = pairs(&[("a", "b"), ("b", "c"), ("a", "d")]);
        let all = pairs(&[("a", "b"), ("b", "c"), ("a", "d"), ("c", "a"), ("b", "d")]);
        let opts = LayoutOptions::default();
        let placed = layout_with(&nodes, &all, &structure, opts);
        let layer = |id| placed.get(id).unwrap().layer;
        assert_eq!(
            (layer("a"), layer("b"), layer("c"), layer("d")),
            (0, 1, 2, 1)
        );
        // The back edge c → a still gets a lane through layer 1; b → d stays laneless.
        assert_eq!(placed.waypoints("c", "a").len(), 2);
        assert!(placed.waypoints("b", "d").is_empty());
        // The sideways edge attaches to the far (bottom) side of both boxes.
        let routes = route_edges(&placed, &all, opts.orientation);
        let bd = routes
            .iter()
            .find(|r| r.from == "b" && r.to == "d")
            .unwrap();
        let (b, d) = (placed.get("b").unwrap(), placed.get("d").unwrap());
        assert!(!bd.forward);
        assert_eq!(bd.start.1, b.y + b.height);
        assert_eq!(bd.end.1, d.y + d.height);
    }

    #[test]
    fn redundant_edges_are_the_ones_a_longer_path_covers() {
        let edges: Vec<(String, String)> = [("a", "b"), ("b", "c"), ("a", "c"), ("c", "a")]
            .iter()
            .map(|(f, t)| (f.to_string(), t.to_string()))
            .collect();
        // a → c is covered by a → b → c; the cycle edge c → a is covered by nothing else.
        assert_eq!(redundant_edges(&edges), vec![false, false, true, false]);
    }

    #[test]
    fn sinking_sources_moves_them_next_to_their_targets() {
        // a → b → c → d, and a lone source s → d.
        let nodes: Vec<LayoutNode> = ["a", "b", "c", "d", "s"]
            .iter()
            .map(|id| node(id))
            .collect();
        let edges = [
            edge("a", "b"),
            edge("b", "c"),
            edge("c", "d"),
            edge("s", "d"),
        ];
        let layer = |opts| {
            let out = layout(&nodes, &edges, opts);
            out.get("s").unwrap().layer
        };
        assert_eq!(layer(LayoutOptions::default()), 0);
        let sunk = LayoutOptions {
            sink_sources: true,
            ..LayoutOptions::default()
        };
        assert_eq!(layer(sunk), 2);
    }
}
