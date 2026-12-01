//! The Changes list (ADR 0022): every file the branch changed, grouped by component,
//! as an overlay over the current level. `g` (or a click on the change line in the
//! Level 1 bar) opens it; j/k or arrows move, Enter opens the file at Level 4 with its
//! diff, Esc closes. An overlay for now; step B moves it into the context panel.

use gpui::{AnyElement, Context, div, point, prelude::*, px, rgb};

use crate::map_view::ChangedFile;
use crate::workspace::ZoomLevel;
use crate::{ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, ROW_SELECTED, TEXT};

const ROW: f32 = 26.0;
const AMBER: u32 = 0xe5b567;

/// One row of the list: a component heading or a file (an index into the file list).
enum Row {
    Heading(String),
    File(usize),
}

/// The list's rows: a heading whenever the component changes, then its files.
fn rows(files: &[ChangedFile]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut current: Option<Option<&str>> = None;
    for (i, file) in files.iter().enumerate() {
        let component = file.component.as_deref();
        if current != Some(component) {
            rows.push(Row::Heading(
                component.unwrap_or("Outside any project").to_owned(),
            ));
            current = Some(component);
        }
        rows.push(Row::File(i));
    }
    rows
}

impl ConcedeRoot {
    fn changed_files(&self) -> &[ChangedFile] {
        self.ws.heat().map(|h| h.files.as_slice()).unwrap_or(&[])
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
        self.ws.changes_selected = shown
            .and_then(|p| {
                self.changed_files()
                    .iter()
                    .position(|f| f.path.as_str() == p)
            })
            .unwrap_or(0);
        self.ws.changes_open = true;
        self.reveal_change();
    }

    pub(crate) fn changes_step(&mut self, delta: isize) {
        let count = self.changed_files().len();
        if count == 0 {
            return;
        }
        self.ws.changes_selected =
            (self.ws.changes_selected as isize + delta).clamp(0, count as isize - 1) as usize;
        self.reveal_change();
    }

    /// Enter: open the selected file at Level 4 and close the list.
    pub(crate) fn changes_open_selected(&mut self) {
        let Some(file) = self.changed_files().get(self.ws.changes_selected) else {
            return;
        };
        let path = file.path.clone();
        self.ws.changes_open = false;
        self.open_changed_file(path);
    }

    /// Keep the selected file in view (rows have a fixed height, so this is arithmetic).
    fn reveal_change(&self) {
        let rows = rows(self.changed_files());
        let Some(index) = rows
            .iter()
            .position(|r| matches!(r, Row::File(i) if *i == self.ws.changes_selected))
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
        let files = &heat.files;
        let list = rows(files).into_iter().map(|row| match row {
            Row::Heading(name) => div()
                .h(px(ROW))
                .flex()
                .items_end()
                .px_3()
                .pb_1()
                .text_xs()
                .text_color(rgb(FAINT))
                .child(name)
                .into_any_element(),
            Row::File(i) => {
                let file = &files[i];
                let selected = i == self.ws.changes_selected;
                let (dir, name) = match file.path.as_str().rsplit_once('/') {
                    Some((dir, name)) => (format!("{dir}/"), name.to_owned()),
                    None => (String::new(), file.path.to_string()),
                };
                div()
                    .id(("change", i))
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
                        this.ws.changes_selected = i;
                        this.changes_open_selected();
                        cx.notify();
                    }))
                    .child(div().flex_none().text_color(rgb(TEXT)).child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(FAINT))
                            .child(dir),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(format!("{} line{}", file.lines, plural(file.lines))),
                    )
                    .into_any_element()
            }
        });
        let body = if files.is_empty() {
            div()
                .p_4()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("No changes.")
                .into_any_element()
        } else {
            div()
                .id("changes-list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .pb_2()
                .overflow_y_scroll()
                .track_scroll(&self.ws.changes_scroll)
                .children(list)
                .into_any_element()
        };
        let back = match self.ws.zoom {
            ZoomLevel::Code => "Esc: back to the code",
            _ => "Esc: close",
        };
        div()
            .absolute()
            .top_3()
            .right_4()
            .w(px(560.0))
            .max_h(px(560.0))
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
                    .child(div().text_color(rgb(TEXT)).child("Changes"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(ACCENT))
                            .child(heat.base_label()),
                    )
                    .child(div().text_sm().text_color(rgb(FAINT)).child(format!(
                        "{} file{}",
                        files.len(),
                        plural(files.len() as u32)
                    )))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(FAINT))
                            .child(format!("Enter: open · {back}")),
                    ),
            )
            .child(body)
            .into_any_element()
    }
}

fn plural(n: u32) -> &'static str {
    if n == 1 { "" } else { "s" }
}
