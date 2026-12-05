//! The Changes list (ADR 0022): every changed file as an overlay over the current level.
//! The **uncommitted** files come first, in their own section — the work in progress —
//! then the rest of the branch grouped by component. Under "uncommitted only" (`u`) the
//! branch section is hidden. `g` (or a click on the change line in the Level 1 bar) opens
//! it; j/k or arrows move, Enter opens the file at Level 4 with its diff, Esc closes. An
//! overlay for now; step B moves it into the context panel.

use gpui::{AnyElement, Context, div, point, prelude::*, px, rgb, uniform_list};

use crate::map_view::{ChangeHeat, ChangeLayer};
use crate::{ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, ROW_SELECTED, TEXT};

const ROW: f32 = 26.0;
/// The list scrolls beyond this height.
const MAX_HEIGHT: f32 = 512.0;
const AMBER: u32 = 0xe5b567;
/// The quiet layer's text: committed branch work.
const QUIET: u32 = 0x9a8a6a;

/// One row of the list.
enum Row {
    /// A section ("Uncommitted", "On the branch") with its file count.
    Section(String),
    /// A component heading inside the branch section.
    Component(String),
    /// A file: its index into `ChangeHeat::files`, and whether it's in the uncommitted
    /// section (which shows its uncommitted line count).
    File { file: usize, live: bool },
}

/// The list's rows under `layer`: the uncommitted section, then (unless hidden) the
/// branch's other files with a heading whenever the component changes. A file with both
/// committed and uncommitted change shows once, under Uncommitted.
fn rows(heat: &ChangeHeat, layer: ChangeLayer) -> Vec<Row> {
    let mut rows = Vec::new();
    let live: Vec<usize> = heat
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.live_lines > 0)
        .map(|(i, _)| i)
        .collect();
    let layered = heat.layered();
    if layered || !live.is_empty() {
        rows.push(Row::Section(format!("Uncommitted · {}", count(live.len()))));
    }
    rows.extend(live.iter().map(|&file| Row::File { file, live: true }));
    if layered && layer == ChangeLayer::Uncommitted {
        return rows;
    }
    let rest: Vec<usize> = heat
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.live_lines == 0)
        .map(|(i, _)| i)
        .collect();
    if layered {
        rows.push(Row::Section(format!(
            "Committed on {} · {}",
            heat.branch_name().unwrap_or("the branch"),
            count(rest.len())
        )));
    }
    let mut current: Option<Option<&str>> = None;
    for file in rest {
        let component = heat.files[file].component.as_deref();
        if current != Some(component) {
            rows.push(Row::Component(
                component.unwrap_or("Outside any project").to_owned(),
            ));
            current = Some(component);
        }
        rows.push(Row::File { file, live: false });
    }
    rows
}

fn count(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// One row, drawn. `n` is its position in the list.
fn change_row(
    heat: &ChangeHeat,
    team: &crate::team_view::TeamWatch,
    n: usize,
    row: Row,
    selected_file: Option<usize>,
    cx: &Context<ConcedeRoot>,
) -> AnyElement {
    match row {
        Row::Section(title) => div()
            .w_full()
            .h(px(ROW))
            .flex()
            .items_end()
            .px_3()
            .pb_1()
            .text_sm()
            .text_color(rgb(TEXT))
            .child(title)
            .into_any_element(),
        Row::Component(name) => div()
            .w_full()
            .h(px(ROW))
            .flex()
            .items_end()
            .px_3()
            .pb_1()
            .text_xs()
            .text_color(rgb(FAINT))
            .child(name)
            .into_any_element(),
        Row::File { file, live } => {
            let f = &heat.files[file];
            let selected = Some(file) == selected_file;
            let (dir, name) = match f.path.as_str().rsplit_once('/') {
                Some((dir, name)) => (format!("{dir}/"), name.to_owned()),
                None => (String::new(), f.path.to_string()),
            };
            let lines = if live { f.live_lines } else { f.lines };
            div()
                .id(("change", n))
                .w_full()
                .h(px(ROW))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .text_sm()
                .cursor_pointer()
                .when(selected, |d| d.bg(rgb(ROW_SELECTED)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
                .on_click(cx.listener(move |this, _ev, _window, cx| {
                    if let Some(pos) = this.visible_files().iter().position(|&x| x == file) {
                        this.ws.changes_selected = pos;
                        this.changes_open_selected();
                    }
                    cx.notify();
                }))
                // A slim mark: loud for work in progress, quiet for committed.
                .child(div().flex_none().w(px(3.0)).h(px(14.0)).bg(rgb(if live {
                    AMBER
                } else {
                    DIVIDER
                })))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(if live { TEXT } else { MUTED }))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(FAINT))
                        .child(dir),
                )
                // Which agents of the newest run changed it, in their colours (ADR 0028).
                .children(crate::team_view::touch_dots(
                    &team
                        .agents_on([f.path.as_str()])
                        .into_iter()
                        .filter(|&(_, edited)| edited)
                        .collect::<Vec<_>>(),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(if live { AMBER } else { QUIET }))
                        .child(format!("{lines} line{}", if lines == 1 { "" } else { "s" })),
                )
                .into_any_element()
        }
    }
}

impl ConcedeRoot {
    /// The files in list order (indices into `ChangeHeat::files`); the selection is a
    /// position in this order.
    pub(crate) fn visible_files(&self) -> Vec<usize> {
        let Some(heat) = self.ws.heat() else {
            return Vec::new();
        };
        rows(heat, self.ws.change_layer)
            .into_iter()
            .filter_map(|r| match r {
                Row::File { file, .. } => Some(file),
                _ => None,
            })
            .collect()
    }

    /// `g`: open or close the list (map view only, once the map is read).
    pub(crate) fn toggle_changes(&mut self) {
        if self.ws.changes_open {
            self.ws.changes_open = false;
            return;
        }
        if self.ws.view != crate::View::Map || self.ws.heat().is_none() {
            return;
        }
        // Start on the file being shown at Level 4, if it's in the list.
        let shown = self.ws.code_view.as_ref().map(|v| v.path.clone());
        let files = self.visible_files();
        self.ws.changes_selected = shown
            .and_then(|p| {
                let heat = self.ws.heat()?;
                files.iter().position(|&f| heat.files[f].path.as_str() == p)
            })
            .unwrap_or(0);
        self.ws.changes_open = true;
        self.reveal_change();
    }

    pub(crate) fn changes_step(&mut self, delta: isize) {
        let count = self.visible_files().len();
        if count == 0 {
            return;
        }
        self.ws.changes_selected =
            (self.ws.changes_selected as isize + delta).clamp(0, count as isize - 1) as usize;
        self.reveal_change();
    }

    /// Enter: open the selected file at Level 4 and close the list.
    pub(crate) fn changes_open_selected(&mut self) {
        let files = self.visible_files();
        let (Some(&file), Some(heat)) = (files.get(self.ws.changes_selected), self.ws.heat())
        else {
            return;
        };
        let path = heat.files[file].path.clone();
        self.ws.changes_open = false;
        self.open_file(path);
    }

    /// `u`: show only the uncommitted layer, or the branch too. Keeps the list's
    /// selection on a file that's still shown.
    pub(crate) fn toggle_change_layer(&mut self) {
        self.ws.change_layer = match self.ws.change_layer {
            ChangeLayer::All => ChangeLayer::Uncommitted,
            ChangeLayer::Uncommitted => ChangeLayer::All,
        };
        self.refresh_code();
        let count = self.visible_files().len();
        self.ws.changes_selected = self.ws.changes_selected.min(count.saturating_sub(1));
        self.primed = false;
    }

    /// Keep the selected file in view (rows have a fixed height, so this is arithmetic).
    fn reveal_change(&self) {
        let Some(heat) = self.ws.heat() else {
            return;
        };
        let target = self.visible_files().get(self.ws.changes_selected).copied();
        let Some(index) = rows(heat, self.ws.change_layer)
            .iter()
            .position(|r| matches!(r, Row::File { file, .. } if Some(*file) == target))
        else {
            return;
        };
        let handle = &self.ws.changes_scroll;
        let height = f32::from(handle.bounds().size.height);
        let current = -f32::from(handle.offset().y);
        let top = index as f32 * ROW;
        let next = if height <= 0.0 || top < current {
            // Not laid out yet, or above the view: put it near the top (keep its heading).
            (top - ROW).max(0.0)
        } else if top + ROW > current + height {
            top + ROW - height
        } else {
            return;
        };
        handle.set_offset(point(px(0.0), px(-next)));
    }

    /// The overlay, drawn over the current level's body.
    pub(crate) fn changes_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(heat) = self.ws.heat() else {
            return div().into_any_element();
        };
        let selected_file = self.visible_files().get(self.ws.changes_selected).copied();
        let all = rows(heat, self.ws.change_layer);
        let shown = all.iter().filter(|r| matches!(r, Row::File { .. })).count();
        let height = (all.len() as f32 * ROW).min(MAX_HEIGHT);
        let body = if shown == 0 {
            div()
                .p_4()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("No changes.")
                .into_any_element()
        } else {
            // Only the rows in view are built: a long branch has hundreds. `cx.processor`
            // hands the list a closure that gets the view back when it draws.
            uniform_list(
                "changes-list",
                all.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let Some(heat) = this.ws.heat() else {
                        return Vec::new();
                    };
                    let mut rows = rows(heat, this.ws.change_layer);
                    let end = range.end.min(rows.len());
                    let team = &this.team;
                    rows.drain(range.start.min(end)..end)
                        .enumerate()
                        .map(|(i, row)| {
                            change_row(heat, team, range.start + i, row, selected_file, cx)
                        })
                        .collect()
                }),
            )
            .h(px(height))
            .mb_2()
            .track_scroll(&self.ws.changes_list_scroll)
            .into_any_element()
        };
        let keys = if heat.layered() {
            "⏎ open · u layer · esc"
        } else {
            "⏎ open · esc"
        };
        div()
            .absolute()
            .top_3()
            .right_4()
            .w(px(560.0))
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(DIVIDER))
            .rounded_lg()
            .shadow_lg()
            // Clicks inside the panel shouldn't reach the canvas underneath.
            .occlude()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .child(div().flex_none().text_color(rgb(TEXT)).child("Changes"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(FAINT))
                            .child(heat.base_label()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(FAINT))
                            .child(keys),
                    ),
            )
            .child(body)
            .into_any_element()
    }
}
