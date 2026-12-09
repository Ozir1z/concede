//! Find at Level 4 (close-the-loop step 7c): `ctrl-f` opens a small bar over the code.
//!
//! While the bar is open, typed text goes into the query (through the same input handler as
//! the code, so IME text arrives too), every match in view is tinted and the caret selects
//! the current one. `Enter`/`F3` go to the next match and `shift-Enter`/`shift-F3` to the
//! previous, wrapping round. `Esc` closes the bar and leaves the match selected, so typing
//! carries on from there. The case only matters when the query has a capital letter
//! (`concede_core::text_buffer::smart_case`). Matching is `TextBuffer::find_all`.

use concede_core::Pos;
use concede_core::text_buffer::smart_case;
use gpui::{AnyElement, KeyDownEvent, div, prelude::*, px, rgb};

use crate::{ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, TEXT};

/// Every match, tinted.
pub(crate) const MATCH_BG: u32 = 0x5e5226;
/// The current match.
pub(crate) const CURRENT_BG: u32 = 0xa07818;

/// The find bar's state, on the code view it searches.
#[derive(Debug, Default)]
pub(crate) struct FindState {
    pub(crate) query: String,
    /// Matches in order, as of `revision`.
    pub(crate) matches: Vec<(Pos, Pos)>,
    /// Index into `matches` of the selected one.
    pub(crate) current: Option<usize>,
    /// The buffer revision `matches` belong to.
    revision: u64,
}

impl FindState {
    /// The matches that start on `line`.
    pub(crate) fn on_line(&self, line: usize) -> &[(Pos, Pos)] {
        let from = self.matches.partition_point(|(s, _)| s.line < line);
        let to = self.matches.partition_point(|(s, _)| s.line <= line);
        &self.matches[from..to]
    }

    /// "3 of 17", "no matches", or nothing before a query.
    fn status(&self) -> String {
        match (self.query.is_empty(), self.matches.len(), self.current) {
            (true, _, _) => String::new(),
            (false, 0, _) => "no matches".to_owned(),
            (false, n, Some(i)) => format!("{} of {n}", i + 1),
            (false, n, None) => format!("{n} matches"),
        }
    }
}

impl ConcedeRoot {
    /// The find bar is open (and takes typed text).
    pub(crate) fn is_finding(&self) -> bool {
        self.ws
            .code_view
            .as_ref()
            .is_some_and(|v| v.editing && v.find.is_some())
    }

    /// `ctrl-f`: open the find bar, typing first if needed. A selection on one line becomes
    /// the query; else the last query stays.
    pub(crate) fn open_find(&mut self) -> bool {
        if !self.is_editing() && !self.start_editing(None) {
            return false;
        }
        let Some(view) = self.ws.code_view.as_mut() else {
            return false;
        };
        let Some(buffer) = view.buffer.as_ref() else {
            return false;
        };
        let selected = buffer.selected_text();
        let find = view.find.get_or_insert_with(|| FindState {
            query: view.last_query.clone(),
            ..FindState::default()
        });
        if !selected.is_empty() && !selected.contains('\n') {
            find.query = selected;
        }
        self.refind(false);
        true
    }

    /// `Esc` in the bar: close it, keep the match selected.
    pub(crate) fn close_find(&mut self) {
        if let Some(view) = self.ws.code_view.as_mut()
            && let Some(find) = view.find.take()
        {
            view.last_query = find.query;
        }
    }

    /// Work the matches out again (after the query or the text changed). Unless
    /// `keep_place`, the selection moves to the first match at or after its start.
    fn refind(&mut self, keep_place: bool) {
        let Some(view) = self.ws.code_view.as_mut() else {
            return;
        };
        let (Some(buffer), Some(find)) = (view.buffer.as_mut(), view.find.as_mut()) else {
            return;
        };
        find.matches = buffer.find_all(&find.query, smart_case(&find.query));
        find.revision = buffer.revision();
        let from = buffer.selection().range().0;
        find.current = if find.matches.is_empty() {
            None
        } else if keep_place {
            // The text changed under the bar: stay near the selection, don't move it.
            Some(
                find.matches
                    .partition_point(|(s, _)| *s < from)
                    .min(find.matches.len() - 1),
            )
        } else {
            let i = find.matches.partition_point(|(s, _)| *s < from);
            Some(if i == find.matches.len() { 0 } else { i })
        };
        if !keep_place {
            self.select_current();
        }
    }

    /// Keep the matches in step with the buffer (each frame; cheap when nothing changed).
    pub(crate) fn update_find(&mut self) {
        let stale = self.ws.code_view.as_ref().is_some_and(|v| {
            v.find
                .as_ref()
                .zip(v.buffer.as_ref())
                .is_some_and(|(f, b)| f.revision != b.revision())
        });
        if stale {
            self.refind(true);
        }
    }

    /// Select the current match and scroll to it.
    fn select_current(&mut self) {
        let Some(view) = self.ws.code_view.as_mut() else {
            return;
        };
        let (Some(buffer), Some(find)) = (view.buffer.as_mut(), view.find.as_ref()) else {
            return;
        };
        if let Some(&(start, end)) = find.current.and_then(|i| find.matches.get(i)) {
            buffer.set_selection(concede_core::Selection {
                anchor: start,
                head: end,
            });
            self.caret_follow();
        }
    }

    /// `Enter`/`F3` (`forward`) or `shift-Enter`/`shift-F3`: the next or previous match,
    /// wrapping round. Opens the bar if it's closed and there was a query.
    pub(crate) fn find_step(&mut self, forward: bool) {
        if !self.is_finding() {
            let had_query = self
                .ws
                .code_view
                .as_ref()
                .is_some_and(|v| !v.last_query.is_empty());
            if !had_query || !self.open_find() {
                return;
            }
        }
        let Some(find) = self.ws.code_view.as_mut().and_then(|v| v.find.as_mut()) else {
            return;
        };
        let n = find.matches.len();
        if n == 0 {
            return;
        }
        find.current = Some(match find.current {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => 0,
        });
        self.select_current();
    }

    /// Text typed into the bar.
    pub(crate) fn find_insert(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if let Some(find) = self.ws.code_view.as_mut().and_then(|v| v.find.as_mut()) {
            find.query.push_str(&text);
        }
        self.refind(false);
    }

    /// A key while the bar is open. `false` for keys left to the input handler (text).
    pub(crate) fn find_key(&mut self, ev: &KeyDownEvent) -> bool {
        let stroke = &ev.keystroke;
        let m = stroke.modifiers;
        match stroke.key.as_str() {
            "escape" => self.close_find(),
            "enter" => self.find_step(!m.shift),
            "backspace" => {
                if let Some(find) = self.ws.code_view.as_mut().and_then(|v| v.find.as_mut()) {
                    if m.control || m.alt {
                        find.query.clear();
                    } else {
                        find.query.pop();
                    }
                }
                self.refind(false);
            }
            // Moving keys would act on hidden text: swallowed while the bar is open.
            "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
            | "delete" | "tab" => {}
            _ => return false,
        }
        true
    }

    /// The bar, drawn over the code's top right corner.
    pub(crate) fn find_bar(&self) -> Option<AnyElement> {
        let find = self
            .ws
            .code_view
            .as_ref()
            .filter(|v| v.editing)?
            .find
            .as_ref()?;
        let status = find.status();
        let none = !find.query.is_empty() && find.matches.is_empty();
        Some(
            div()
                .absolute()
                .top(px(6.0))
                .right(px(18.0))
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(DIVIDER))
                .text_sm()
                .child(div().text_color(rgb(MUTED)).child("Find"))
                .child(
                    div()
                        .min_w(px(160.0))
                        .flex()
                        .text_color(rgb(if none { 0xe08080 } else { TEXT }))
                        .child(find.query.clone())
                        // The bar's own caret.
                        .child(div().w(px(2.0)).h(px(16.0)).bg(rgb(TEXT))),
                )
                .child(div().text_color(rgb(MUTED)).child(status))
                .child(
                    div()
                        .text_color(rgb(FAINT))
                        .child("enter next · shift-enter prev · esc close"),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_on_a_line_and_the_status() {
        let p = |line, col| Pos { line, col };
        let find = FindState {
            query: "a".to_owned(),
            matches: vec![(p(0, 1), p(0, 2)), (p(2, 0), p(2, 1)), (p(2, 4), p(2, 5))],
            current: Some(1),
            revision: 0,
        };
        assert_eq!(find.on_line(0).len(), 1);
        assert!(find.on_line(1).is_empty());
        assert_eq!(find.on_line(2).len(), 2);
        assert_eq!(find.status(), "2 of 3");
        let none = FindState {
            query: "zz".to_owned(),
            ..FindState::default()
        };
        assert_eq!(none.status(), "no matches");
        assert_eq!(FindState::default().status(), "");
    }
}
