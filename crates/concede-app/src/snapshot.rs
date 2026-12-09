//! Snapshot mode: open the app straight into a given state, for design iteration and
//! screenshots without driving the keyboard.
//!
//! `CONCEDE_SNAPSHOT` holds space-separated tokens, applied once the map is read:
//! - `select=<Name>`: select that component on Level 1 (by display name);
//! - `zoom`: zoom into the selected component (Level 3);
//! - `stories`: show the story inbox instead of the map;
//! - `portfolio`: Level 0; `lens` or `lens=<n>`: the Level 2 story lens (on story n);
//! - `code`: after `zoom`, walk into the first member and open its code (Level 4);
//! - `changes`: open the Changes list; `change=<n>`: open the n-th changed file (from 0)
//!   at Level 4 with its diff;
//! - `agent=<n>`: once the newest agent run is read, open agent n's details in the agent
//!   panel (0 is the lead); `viewrun`: view the run on every level (ADR 0028);
//!   `runfile=<n>`: view it with its n-th changed file open at Level 4;
//! - `keys=j,j,u,n`: once everything is read, press these keys in order, through the app's
//!   own key dispatch (GPUI names: `enter`, `escape`, `ctrl-s`). Each waits for the reads
//!   the last one started, and where the app is gets printed to stderr in between. Keys
//!   that write (reviews, code mode) really write. `type:text` types `text` through the
//!   editor's input path (`~` for a space), since pressed keys carry no text; `wait:N`
//!   pauses N seconds, for an edit from outside the app.
//!
//! `CONCEDE_WINDOW=<w>x<h>` sets the initial window size. Both are developer aids: they
//! never change what the app shows unless set.

use std::time::{Duration, Instant};

use gpui::{App, Keystroke, WeakEntity, Window};

use crate::ConcedeRoot;
use crate::map_view::MapState;

/// Time for a frame or two between keys, so one that depends on the last layout (scrolling
/// to the selection) sees it.
const SETTLE: Duration = Duration::from_millis(100);
/// Give up waiting for a read after this long.
const READ_LIMIT: Duration = Duration::from_secs(30);

/// The state to open into.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) select: Option<String>,
    pub(crate) zoom: bool,
    pub(crate) stories: bool,
    pub(crate) portfolio: bool,
    pub(crate) lens: Option<usize>,
    pub(crate) code: bool,
    pub(crate) changes: bool,
    pub(crate) change: Option<usize>,
    pub(crate) agent: Option<usize>,
    pub(crate) run_file: Option<usize>,
    pub(crate) view_run: bool,
    pub(crate) keys: Vec<String>,
}

impl Snapshot {
    pub(crate) fn from_env() -> Option<Self> {
        std::env::var("CONCEDE_SNAPSHOT")
            .ok()
            .map(|spec| Self::parse(&spec))
    }

    fn parse(spec: &str) -> Self {
        let mut snap = Self::default();
        for token in spec.split_whitespace() {
            match token.split_once('=') {
                Some(("select", name)) => snap.select = Some(name.to_owned()),
                None if token == "zoom" => snap.zoom = true,
                None if token == "stories" => snap.stories = true,
                None if token == "portfolio" => snap.portfolio = true,
                None if token == "lens" => snap.lens = Some(0),
                Some(("lens", n)) if n.parse::<usize>().is_ok() => snap.lens = n.parse().ok(),
                None if token == "code" => snap.code = true,
                None if token == "changes" => snap.changes = true,
                Some(("change", n)) if n.parse::<usize>().is_ok() => snap.change = n.parse().ok(),
                Some(("agent", n)) if n.parse::<usize>().is_ok() => snap.agent = n.parse().ok(),
                Some(("runfile", n)) if n.parse::<usize>().is_ok() => {
                    snap.run_file = n.parse().ok();
                }
                None if token == "viewrun" => snap.view_run = true,
                Some(("keys", keys)) => snap.keys = keys.split(',').map(str::to_owned).collect(),
                _ => eprintln!("concede: ignoring snapshot token {token:?}"),
            }
        }
        snap
    }
}

/// Press the `keys=` keys, one after another, when the app is done reading.
///
/// Rust note: the task holds the view weakly and goes through the window for each key, as
/// the platform does. Dispatching from inside a view update would panic: the key's own
/// listener updates the view too.
pub(crate) fn press_keys(view: WeakEntity<ConcedeRoot>, window: &mut Window, cx: &mut App) {
    let keys = Snapshot::from_env().unwrap_or_default().keys;
    if keys.is_empty() {
        return;
    }
    window
        .spawn(cx, async move |cx| {
            // After the last key, go round once more to print where it led.
            for key in keys.into_iter().map(Some).chain([None]) {
                let started = Instant::now();
                loop {
                    cx.background_executor().timer(SETTLE).await;
                    match view.read_with(cx, |view, _| view.is_reading()) {
                        Ok(true) if started.elapsed() < READ_LIMIT => {}
                        Ok(true) => {
                            eprintln!("concede: snapshot: still reading, going on");
                            break;
                        }
                        Ok(false) => break,
                        Err(_) => return, // the window closed
                    }
                }
                let Ok(state) = view.read_with(cx, |view, _| view.describe()) else {
                    return;
                };
                eprintln!("concede: state {state}");
                let Some(key) = key else { break };
                if let Some(seconds) = key.strip_prefix("wait:").and_then(|s| s.parse().ok()) {
                    // A pause, for something outside the app to happen (an agent's edit).
                    eprintln!("concede: waiting {seconds}s");
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(seconds))
                        .await;
                    continue;
                }
                if let Some(text) = key.strip_prefix("type:") {
                    let text = text.replace('~', " ");
                    if view
                        .update(cx, |view, cx| {
                            view.edit_insert(&text);
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    eprintln!("concede: typed {text:?}");
                    continue;
                }
                let handled = cx.update(|window, cx| {
                    let stroke = Keystroke::parse_with_os(&key, cx.platform_info().os);
                    stroke.map(|stroke| window.dispatch_keystroke(stroke, cx))
                });
                match handled {
                    Ok(Ok(true)) => eprintln!("concede: key {key}"),
                    Ok(Ok(false)) => eprintln!("concede: key {key} did nothing"),
                    Ok(Err(e)) => eprintln!("concede: {e}"),
                    Err(_) => return,
                }
            }
            eprintln!("concede: keys done");
        })
        .detach();
}

impl ConcedeRoot {
    /// Whether a background read is running that will change what's on screen.
    fn is_reading(&self) -> bool {
        self.opening_run
            || !self.team.polled
            || matches!(self.ws.map, MapState::Loading)
            || self.ws.changes_loading
            || self.ws.inbox_loading
            || self.ws.pending_code.is_some()
            || (self.ws.zoom == crate::ZoomLevel::Code
                && self.ws.code_view.is_none()
                && !self.ws.code_empty)
    }

    /// Where the app is, in one line, for the key log.
    fn describe(&self) -> String {
        let ws = &self.ws;
        let scroll = |handle: &gpui::ScrollHandle| {
            let (at, max) = (handle.offset(), handle.max_offset());
            format!(
                "{:.0},{:.0} of {:.0},{:.0}",
                -f32::from(at.x),
                -f32::from(at.y),
                f32::from(max.x),
                f32::from(max.y)
            )
        };
        let selected = ws.arch().and_then(|arch| {
            let index = arch.at(ws.arch_selected?)?;
            Some(arch.nodes[index].name.to_string())
        });
        let code = ws.code_view.as_ref().map(|code| {
            let edit = code.buffer.as_ref().map(|b| {
                let c = b.caret();
                let find = code.find.as_ref().map_or(String::new(), |f| {
                    format!(
                        " find {:?} {}/{}",
                        f.query,
                        f.current.map_or(0, |i| i + 1),
                        f.matches.len()
                    )
                });
                format!(
                    " edit {} caret {}:{}{}{find} ",
                    code.editing,
                    c.line + 1,
                    c.col + 1,
                    if b.is_modified() { " modified" } else { "" }
                )
            });
            format!(
                "{}{} change {}/{} rows {} uncommitted {} scroll {}",
                edit.unwrap_or_default(),
                code.path,
                ws.code_hunk + 1,
                code.hunk_rows.len(),
                code.rows.len(),
                code.live_changes,
                scroll(&ws.code_view_scroll)
            )
        });
        let place = if ws.run.is_some() { "run" } else { "checkout" };
        format!(
            "{place} {:?} {:?} project {selected:?} node {:?} layer {:?} changes open {} \
             | map scroll {} | tree {} | code {code:?}",
            ws.view,
            ws.zoom,
            ws.map_selected,
            ws.change_layer,
            ws.changes_open,
            scroll(&ws.arch_scroll),
            self.describe_tree(),
        )
    }
}

/// The initial window size from `CONCEDE_WINDOW` (`1400x900`), if set and valid.
pub(crate) fn window_size() -> Option<(f32, f32)> {
    let spec = std::env::var("CONCEDE_WINDOW").ok()?;
    let (w, h) = spec.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokens_and_skips_unknown_ones() {
        let snap = Snapshot::parse("select=Web zoom bogus");
        assert_eq!(snap.select.as_deref(), Some("Web"));
        assert!(snap.zoom);
        assert!(!snap.stories);
    }

    #[test]
    fn parses_keys_in_order() {
        let snap = Snapshot::parse("change=0 keys=j,enter,ctrl-s");
        assert_eq!(snap.keys, ["j", "enter", "ctrl-s"]);
    }
}
