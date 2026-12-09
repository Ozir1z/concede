//! Templates for the zoom levels around Levels 1 and 3 (ADR 0015), so the whole zoom path
//! can be walked and judged before each level gets its real depth:
//!
//! - **Level 0, Portfolio**: the open repository as a card (Phase 7 adds more workspaces).
//! - **Level 2, Story lens**: Level 1 seen through one change story — the projects it
//!   touched glow, and what depends on them is marked as the ripple. Uses the recorded
//!   stories; with `CONCEDE_FIXTURES=1` and none recorded, clearly labelled examples.
//! - **Level 4, Code**: lives in `code_level.rs` (the file with its diff, ADR 0022).

use gpui::{AnyElement, Context, div, prelude::*, px, rgb};

use crate::arch_view::ArchModel;
use crate::workspace::ZoomLevel;
use crate::{ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_SELECTED, TEXT};

/// The story lens's colour: touched projects and the story's arrows.
pub(crate) const LENS: u32 = 0xe5b567;
/// What depends on a touched project: possibly affected.
pub(crate) const RIPPLE: u32 = 0x7d6a45;
/// A touched box's background tint.
pub(crate) const LENS_BG: u32 = 0x3a3326;

/// One story as the lens shows it.
#[derive(Debug, Clone)]
pub(crate) struct LensStory {
    pub(crate) title: String,
    pub(crate) status: String,
    pub(crate) decisions: usize,
    /// Repo paths the story touched.
    pub(crate) files: Vec<String>,
    /// The lines its unreviewed decisions changed, where they are now (`None` for the
    /// examples, which only know files). Shared: the lens rebuilds stories each frame.
    pub(crate) spans: Option<std::sync::Arc<concede_core::ChangeSet>>,
    /// Made up from the code (`CONCEDE_FIXTURES`), not recorded.
    pub(crate) example: bool,
}

impl LensStory {
    /// Its change set: the recorded lines, or for an example its whole files.
    pub(crate) fn change_set(&self) -> concede_core::ChangeSet {
        if let Some(spans) = &self.spans {
            return (**spans).clone();
        }
        let whole = concede_core::LineRange::new(1, u32::MAX).ok();
        concede_core::ChangeSet::from_story_lines(
            None,
            self.files.iter().filter_map(|f| {
                Some((concede_core::RepoPath::new(f.clone()).ok()?, whole?, false))
            }),
        )
    }
}

/// The child-index path of the first node (depth first, in map order) that `hit`.
fn first_path(
    nodes: &[concede_core::MapNode],
    path: &mut Vec<usize>,
    hit: &dyn Fn(&concede_core::MapNode) -> bool,
) -> Option<Vec<usize>> {
    for (i, node) in nodes.iter().enumerate() {
        path.push(i);
        if hit(node) {
            return Some(path.clone());
        }
        if let Some(found) = first_path(&node.children, path, hit) {
            return Some(found);
        }
        path.pop();
    }
    None
}

/// The story lens carried into Level 3: the types and members the story changed, and
/// the types that use a changed type directly (one step, like Level 1's ripple).
#[derive(Debug, Clone, Default)]
pub(crate) struct LensNodes {
    pub(crate) changed: std::collections::BTreeMap<String, concede_core::Heat>,
    pub(crate) ripple: std::collections::HashSet<String>,
}

impl LensNodes {
    pub(crate) fn of(story: &LensStory, code: &concede_core::CodeMap) -> Self {
        let changed = story.change_set().node_heat(code);
        let types: std::collections::HashSet<&str> = code
            .nodes()
            .filter(|n| n.kind.is_type())
            .map(|n| n.id.as_str())
            .collect();
        let ripple = code
            .edges
            .iter()
            .filter(|e| changed.contains_key(&e.to) && types.contains(e.to.as_str()))
            .filter(|e| !changed.contains_key(&e.from))
            .map(|e| e.from.clone())
            .collect();
        Self { changed, ripple }
    }

    /// How many types the story changed.
    pub(crate) fn changed_types(&self, code: &concede_core::CodeMap) -> usize {
        code.nodes()
            .filter(|n| n.kind.is_type() && self.changed.contains_key(&n.id))
            .count()
    }
}

/// Whether example stories are wanted (`CONCEDE_FIXTURES=1`).
pub(crate) fn fixtures_enabled() -> bool {
    std::env::var_os("CONCEDE_FIXTURES").is_some_and(|v| v != "0")
}

/// Three example stories made up from the architecture, deterministically: one in the
/// biggest projects, one in the most depended-on project (a wide ripple), one small.
pub(crate) fn example_stories(arch: &ArchModel) -> Vec<LensStory> {
    let mut by_size: Vec<usize> = (0..arch.nodes.len())
        .filter(|&i| !arch.nodes[i].group)
        .collect();
    by_size.sort_by_key(|&i| std::cmp::Reverse(arch.structures[i].files.len()));
    let files = |i: Option<&usize>, n: usize| -> Vec<String> {
        i.map(|&i| {
            arch.structures[i]
                .files
                .iter()
                .take(n)
                .map(|f| f.to_string())
                .collect()
        })
        .unwrap_or_default()
    };
    let core = arch.most_depended_on();
    let story = |title: &str, files: Vec<String>, decisions| LensStory {
        title: format!("Example: {title}"),
        status: "unreviewed".to_owned(),
        decisions,
        files,
        spans: None,
        example: true,
    };
    let mut cancel = files(by_size.first(), 3);
    cancel.extend(files(by_size.get(1), 1));
    vec![
        story("cancel an order", cancel, 4),
        story("stock per catalog item", files(core.as_ref(), 2), 3),
        story("discount code", files(by_size.get(2), 1), 1),
    ]
    .into_iter()
    .filter(|s| !s.files.is_empty())
    .collect()
}

/// The levels in zoom order, with their number and name for the level bar.
const LEVELS: [(ZoomLevel, &str); 5] = [
    (ZoomLevel::Portfolio, "Portfolio"),
    (ZoomLevel::Architecture, "Architecture"),
    (ZoomLevel::Story, "Story"),
    (ZoomLevel::Structure, "Structure"),
    (ZoomLevel::Code, "Code"),
];

impl ConcedeRoot {
    // ---- Moving between levels -----------------------------------------------------

    /// One step up (Esc, the mouse's back button): clear a Level 1 selection first, then
    /// zoom out level by level to the portfolio.
    pub(crate) fn go_back(&mut self) {
        if self.ws.changes_open {
            self.ws.changes_open = false;
            return;
        }
        match self.ws.zoom {
            ZoomLevel::Portfolio => {}
            ZoomLevel::Architecture => {
                if self.ws.arch_selected.is_some() {
                    self.arch_clear();
                } else {
                    self.open_portfolio();
                }
            }
            ZoomLevel::Story => self.toggle_story_lens(),
            ZoomLevel::Structure => {
                if !self.map_step(concede_core::MapStep::Out) {
                    if self.ws.component.is_some() {
                        self.zoom_out();
                    } else {
                        self.open_portfolio();
                    }
                }
            }
            ZoomLevel::Code if self.in_tree() && !self.ws.code_empty => {
                self.ws.tree.focused = false
            }
            ZoomLevel::Code => self.close_code(),
        }
    }

    /// Whether the level bar can jump to `level` from here: Level 3 needs a project
    /// (selected, or zoomed into) when the repo has projects. Levels 1 and 2 need projects.
    /// Level 4 opens the selected type or member, else the tree.
    fn level_reachable(&self, level: ZoomLevel) -> bool {
        let has_arch = self.ws.arch().is_some();
        match level {
            ZoomLevel::Portfolio => true,
            ZoomLevel::Architecture | ZoomLevel::Story => has_arch,
            ZoomLevel::Structure => {
                !has_arch || self.ws.component.is_some() || self.ws.arch_selected.is_some()
            }
            ZoomLevel::Code => true,
        }
    }

    /// Jump straight to `level` (a click on the level bar), keeping the place where it
    /// makes sense: the selected project, the Level 3 selection.
    pub(crate) fn jump_to(&mut self, level: ZoomLevel) {
        if level == self.ws.zoom || !self.level_reachable(level) {
            return;
        }
        let leaving_code = self.ws.zoom == ZoomLevel::Code;
        if leaving_code {
            self.close_code();
        }
        match level {
            ZoomLevel::Portfolio => self.open_portfolio(),
            ZoomLevel::Architecture | ZoomLevel::Story => {
                self.ws.component = None;
                self.ws.zoom = level;
                self.arch_reveal_selected();
                self.primed = false;
            }
            ZoomLevel::Structure => {
                // Leaving Level 4 already landed on Level 3 when it was opened from there.
                if leaving_code && self.ws.zoom == ZoomLevel::Structure {
                    return;
                }
                if self.ws.arch().is_none() {
                    self.ws.zoom = ZoomLevel::Structure;
                } else if self.ws.component.is_some() {
                    self.ws.zoom = ZoomLevel::Structure;
                    self.ws.map_reveal.set(true);
                } else {
                    self.zoom_in();
                }
                self.primed = false;
            }
            ZoomLevel::Code => {
                if self.ws.zoom != ZoomLevel::Structure || !self.open_code() {
                    self.open_tree();
                }
            }
        }
    }

    /// The bar under the header: every level as a step, the current one lit, reachable
    /// ones clickable; then where you are inside it.
    pub(crate) fn level_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.ws.zoom;
        let mut steps = div().flex().items_center().gap_1();
        for (i, &(level, name)) in LEVELS.iter().enumerate() {
            let active = level == current;
            let reachable = self.level_reachable(level);
            if i > 0 {
                steps = steps.child(div().text_xs().text_color(rgb(DIVIDER)).child("›"));
            }
            steps = steps.child(
                div()
                    .id(("level", i))
                    .flex()
                    .items_baseline()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_sm()
                    .when(active, |d| d.bg(rgb(ROW_SELECTED)))
                    .when(!active && reachable, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(rgb(crate::ROW_HOVER)))
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.jump_to(level);
                                cx.notify();
                            }))
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if active { ACCENT } else { FAINT }))
                            .child(i.to_string()),
                    )
                    .child(
                        div()
                            .text_color(rgb(if active {
                                TEXT
                            } else if reachable {
                                MUTED
                            } else {
                                DIVIDER
                            }))
                            .child(name),
                    ),
            );
        }
        div()
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py_1p5()
            .border_b_1()
            .border_color(rgb(DIVIDER))
            .bg(rgb(PANEL))
            .child(steps)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(FAINT))
                    .child(self.place()),
            )
            .children(self.task_button(cx))
            .into_any_element()
    }

    /// Where you are inside the current level, for the level bar.
    fn place(&self) -> String {
        let repo = &self.ws.display_name;
        let project = || {
            self.ws
                .arch()
                .zip(self.ws.component)
                .map(|(a, i)| a.nodes[i].name.clone())
        };
        match self.ws.zoom {
            ZoomLevel::Portfolio => "all repositories".to_owned(),
            ZoomLevel::Architecture => {
                let selected = self
                    .ws
                    .arch()
                    .zip(self.ws.arch_selected)
                    .and_then(|(a, pos)| a.at(pos).map(|i| a.nodes[i].name.clone()));
                match selected {
                    Some(name) => format!("{repo} · {name} selected"),
                    None => repo.clone(),
                }
            }
            ZoomLevel::Story => match self.lens_story() {
                Some(story) => format!("{repo} · {}", story.title),
                None => repo.clone(),
            },
            ZoomLevel::Structure => {
                let trail = self
                    .ws
                    .structure()
                    .map(|m| {
                        m.ancestry(&self.ws.map_selected)
                            .iter()
                            .map(|n| n.name.clone())
                            .collect::<Vec<_>>()
                            .join(" › ")
                    })
                    .unwrap_or_default();
                match project() {
                    Some(p) => format!("{repo} · {p} · {trail}"),
                    None => format!("{repo} · {trail}"),
                }
            }
            ZoomLevel::Code => {
                let Some(v) = &self.ws.code_view else {
                    return repo.clone();
                };
                let at = match v.focus {
                    Some((start, _)) => format!("{}:{start}", v.path),
                    None => v.path.clone(),
                };
                match project().filter(|_| self.ws.code_from == ZoomLevel::Structure) {
                    Some(p) => format!("{repo} · {p} · {}  ({at})", v.title),
                    None => format!("{repo} · {}  ({at})", v.title),
                }
            }
        }
    }

    // ---- Level 0 -------------------------------------------------------------------

    /// Zoom out from Level 1 to the portfolio.
    pub(crate) fn open_portfolio(&mut self) {
        self.ws.zoom = ZoomLevel::Portfolio;
        self.primed = false;
    }

    /// Open the repository from the portfolio: its home level.
    pub(crate) fn enter_repository(&mut self) {
        self.ws.zoom = if self.ws.arch().is_some() {
            ZoomLevel::Architecture
        } else {
            ZoomLevel::Structure
        };
        self.primed = false;
    }

    /// Level 0: one card per workspace. Today that's this repository, plus a placeholder
    /// for adding more (Phase 7).
    pub(crate) fn portfolio_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let stat = |label: String| div().text_sm().text_color(rgb(MUTED)).child(label);
        let (projects, deps, types) = self.ws.arch().map_or((0, 0, 0), |a| {
            (
                a.components.components.len(),
                a.dependency_count(),
                a.nodes.iter().map(|n| n.types()).sum::<u32>(),
            )
        });
        let recorded = self.ws.data.stories.len();
        let examples = self.ws.example_stories.len();
        let unreviewed = self.ws.data.total();
        let card = div()
            .id("portfolio-repo")
            .w(px(340.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(ACCENT))
            .cursor_pointer()
            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _window, cx| {
                if ev.click_count() >= 2 {
                    this.enter_repository();
                }
                cx.notify();
            }))
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(TEXT))
                    .child(self.ws.display_name.clone()),
            )
            .child(stat(format!(
                "{projects} projects · {deps} dependencies · {types} types"
            )))
            .children(self.ws.arch().map(|arch| arch.thumbnail()))
            .child(stat(match (unreviewed, recorded, examples) {
                (_, 0, 0) => "no agent stories yet".to_owned(),
                (_, 0, n) => format!("no agent stories yet ({n} examples)"),
                (0, n, _) => format!("{n} stories, all reviewed"),
                (u, n, _) => format!("{n} stories · {u} decisions to review"),
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .child(self.ws.root.display().to_string()),
            );
        let add = div()
            .w(px(340.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap_1()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(rgb(DIVIDER))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("More repositories".to_owned()),
            )
            .child(
                div().text_xs().text_color(rgb(FAINT)).child(
                    "Workspaces and mission control arrive in Phase 7: every repo you work on, \
                 with its agents and what needs you."
                        .to_owned(),
                ),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p_8()
            .gap_4()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(FAINT))
                    .child("Portfolio".to_owned()),
            )
            .child(div().flex().flex_wrap().gap_4().child(card).child(add))
            .into_any_element()
    }

    // ---- Level 2 -------------------------------------------------------------------

    /// Toggle the story lens on Level 1.
    pub(crate) fn toggle_story_lens(&mut self) {
        self.ws.zoom = match self.ws.zoom {
            ZoomLevel::Architecture => ZoomLevel::Story,
            ZoomLevel::Story => ZoomLevel::Architecture,
            other => other,
        };
        let count = self.ws.lens_stories().len();
        self.ws.story_selected = self.ws.story_selected.min(count.saturating_sub(1));
        self.primed = false;
    }

    /// Move the lens to the next or previous story.
    pub(crate) fn story_step(&mut self, delta: isize) {
        let last = self.ws.lens_stories().len().saturating_sub(1);
        self.ws.story_selected = self
            .ws
            .story_selected
            .saturating_add_signed(delta)
            .min(last);
    }

    /// The story the lens shows, if any.
    pub(crate) fn lens_story(&self) -> Option<LensStory> {
        self.ws
            .lens_stories()
            .into_iter()
            .nth(self.ws.story_selected)
    }

    /// Zoom from the lens into the project the story touched most (Level 3).
    pub(crate) fn story_zoom_in(&mut self) {
        let Some(story) = self.lens_story() else {
            return;
        };
        let Some(arch) = self.ws.arch() else { return };
        let lens = arch.lens(&story.files, story.spans.as_deref());
        let Some(target) = (0..lens.touched.len())
            .filter(|&i| lens.touched[i] > 0)
            .max_by_key(|&i| (lens.touched[i], std::cmp::Reverse(i)))
        else {
            return;
        };
        if let Some(pos) = arch.order.iter().position(|&i| i == target) {
            self.ws.arch_selected = Some(pos);
            self.zoom_in();
            self.ws.zoomed_from = ZoomLevel::Story;
            // The lens comes along: Level 3 marks what the story changed, to the line.
            self.ws.lens_nodes = self.ws.code_map().map(|code| LensNodes::of(&story, code));
            // Start on the first type the story changed, not the first namespace.
            let first = match (&self.ws.lens_nodes, self.ws.structure()) {
                (Some(lens), Some(map)) => first_path(&map.roots, &mut Vec::new(), &|n| {
                    n.kind.is_type() && lens.changed.contains_key(&n.id)
                }),
                _ => None,
            };
            if let Some(path) = first {
                self.ws.map_selected = path;
            }
        }
    }

    /// Level 2's story list, shown beside the lensed architecture.
    pub(crate) fn story_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let stories = self.ws.lens_stories();
        let selected = self.ws.story_selected;
        let mut list = div()
            .id("story-list")
            .w(px(280.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_r_1()
            .border_color(rgb(DIVIDER))
            .overflow_y_scroll()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .child("Stories".to_owned()),
            );
        if stories.is_empty() {
            list = list.child(
                div().px_2().text_sm().text_color(rgb(MUTED)).child(
                    "No agent stories recorded yet. Run an agent session with capture on, \
                 or set CONCEDE_FIXTURES=1 for examples."
                        .to_owned(),
                ),
            );
        }
        for (i, story) in stories.iter().enumerate() {
            let is_selected = i == selected;
            list = list.child(
                div()
                    .id(("story", i))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .when(is_selected, |d| d.bg(rgb(ROW_SELECTED)))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                            this.ws.story_selected = i;
                            if ev.click_count() >= 2 {
                                this.story_zoom_in();
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(if is_selected { TEXT } else { MUTED }))
                            .child(story.title.clone()),
                    )
                    .child(div().text_xs().text_color(rgb(FAINT)).child(format!(
                        "{} · {} decision{} · {} file{}{}",
                        story.status,
                        story.decisions,
                        if story.decisions == 1 { "" } else { "s" },
                        story.files.len(),
                        if story.files.len() == 1 { "" } else { "s" },
                        if story.example { " · example" } else { "" },
                    ))),
            );
        }
        list.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use concede_core::{CodeMap, LineRange, RepoPath};

    #[test]
    fn the_lens_at_level_3_marks_changed_lines_and_their_users() {
        let item =
            "namespace S {\nclass Item {\nint A() { return 1; }\nint B() { return 2; }\n}\n}\n";
        let files = [
            ("Item.cs", item),
            (
                "Use.cs",
                "namespace S { class Use { Item Get() { return null; } } }",
            ),
            ("Other.cs", "namespace S { class Other { } }"),
        ];
        let code =
            CodeMap::from_sources(files.iter().map(|(p, s)| (RepoPath::new(*p).unwrap(), *s)));
        let story = LensStory {
            title: "t".to_owned(),
            status: "unreviewed".to_owned(),
            decisions: 1,
            files: vec!["Item.cs".to_owned()],
            spans: Some(std::sync::Arc::new(
                concede_core::ChangeSet::from_story_lines(
                    None,
                    [(
                        RepoPath::new("Item.cs").unwrap(),
                        LineRange::new(4, 4).unwrap(),
                        false,
                    )],
                ),
            )),
            example: false,
        };
        let lens = LensNodes::of(&story, &code);
        assert!(
            lens.changed.contains_key("S.Item.B"),
            "{:?}",
            lens.changed.keys()
        );
        assert!(!lens.changed.contains_key("S.Item.A"), "line 3 untouched");
        assert!(lens.ripple.contains("S.Use"));
        assert!(!lens.ripple.contains("S.Other"));
        assert_eq!(lens.changed_types(&code), 1);
        // An example knows only files: the whole file counts.
        let example = LensStory {
            spans: None,
            example: true,
            ..story
        };
        assert!(
            LensNodes::of(&example, &code)
                .changed
                .contains_key("S.Item.A")
        );
    }
}
