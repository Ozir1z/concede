//! Viewing an agent run on every level (ADR 0028): the run's worktree opens as a workspace
//! of its own, read-only, with its change set measured from the commit the run started
//! from. Every level then shows the run as it shows your checkout: the map, heat, "show only
//! changed", the Changes list, the story lens and Level 4's diff. A bar on top says whose
//! work it is; `o` (or a click on the bar) goes back to your checkout, where you left it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use concede_core::{BranchBase, CommitId, RepoPath, Run};
use gpui::{AnyElement, Context, div, prelude::*, rgb};

use crate::workspace::Workspace;
use crate::{ConcedeRoot, DIVIDER, FAINT, TEXT, load_app};

/// A live run's change set is read again at most this often while it's on screen.
const LIVE_REFRESH: Duration = Duration::from_secs(2);

/// The bar's colours: the change amber on a dark warm ground, like the run's own heat.
const BAR_BG: u32 = 0x2a2620;
const BAR_ACCENT: u32 = 0xe5b567;

/// What a run workspace knows about its run.
#[derive(Debug, Clone)]
pub(crate) struct RunView {
    pub(crate) task: String,
    pub(crate) branch: Option<String>,
    /// Where its change set is measured from; `None` for runs saved before the start was
    /// recorded (they're measured like a branch, from the default branch).
    pub(crate) base: Option<BranchBase>,
}

impl RunView {
    /// `base` is where the run started (`concede_core::run_base`).
    fn of(run: &Run, base: Option<CommitId>) -> Self {
        let header = run.header.as_ref();
        let branch = header.and_then(|h| h.branch.clone());
        let base = base.map(|commit| BranchBase {
            branch: branch.clone(),
            base_name: "run start".to_owned(),
            commit,
        });
        Self {
            task: header.map(|h| h.title().to_owned()).unwrap_or_default(),
            branch,
            base,
        }
    }
}

/// The run's worktree, when it still exists.
pub(crate) fn run_dir(run: &Run) -> Option<PathBuf> {
    run.cwd.as_deref().map(PathBuf::from).filter(|d| d.is_dir())
}

pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .is_some_and(|a| Some(a) == b.canonicalize().ok())
}

impl ConcedeRoot {
    /// Whether the newest run is the workspace on screen.
    pub(crate) fn viewing_run(&self) -> bool {
        self.ws.run.is_some()
    }

    /// Look at the newest run on every level, opening `file` at Level 4 once it's there.
    /// Its workspace is reused if it's open; a run whose worktree is gone says so instead.
    pub(crate) fn view_run(&mut self, file: Option<RepoPath>, cx: &mut Context<Self>) {
        // A copy, so `self` is free to change below (the run is small).
        let Some(run) = self.team.run().cloned() else {
            return;
        };
        let Some(dir) = run_dir(&run) else {
            self.team.notice = Some(crate::team_view::Notice::problem(
                "This run's worktree is gone (merged or dropped), so it can't be viewed.",
            ));
            cx.notify();
            return;
        };
        self.team.notice = None;
        // The panel is the run's legend: show it with the run.
        self.team.shown = true;
        if same_dir(&self.ws.root, &dir) {
            if let Some(file) = file {
                self.open_file(file);
            }
            cx.notify();
            return;
        }
        if let Some(id) = self
            .parked
            .iter()
            .find(|w| same_dir(&w.root, &dir))
            .map(|w| w.id)
        {
            self.switch_workspace(id, cx);
            self.open_when_ready(file);
            return;
        }
        if self.opening_run {
            return; // already on its way
        }
        self.opening_run = true;
        let home_name = self.ws_named_home();
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            let read_dir = dir.clone();
            // The decision log and the run's start both need disk and git: off the UI thread.
            let (data, view) = cx
                .background_executor()
                .spawn(async move {
                    let base = concede_core::run_base(&home, &run);
                    (load_app(&read_dir), RunView::of(&run, base))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.opening_run = false;
                let mut ws = Workspace::new(dir, data);
                ws.display_name = format!("{home_name} · agent run");
                ws.run = Some(view);
                ws.open_after_load = file;
                ws.place_after_load = this.map_runs.place.take();
                this.open_workspace(ws, cx);
            });
        })
        .detach();
    }

    /// The checkout's display name, for naming a run's workspace after it.
    fn ws_named_home(&self) -> String {
        std::iter::once(&self.ws)
            .chain(&self.parked)
            .find(|w| w.run.is_none())
            .map(|w| w.display_name.clone())
            .unwrap_or_else(|| "repository".to_owned())
    }

    /// Open `file` at Level 4 now if the map is read, else when it is.
    fn open_when_ready(&mut self, file: Option<RepoPath>) {
        let Some(file) = file else { return };
        if matches!(self.ws.map, crate::map_view::MapState::Ready(_)) {
            self.open_file(file);
        } else {
            self.ws.open_after_load = Some(file);
        }
    }

    /// New events from the newest run: if it's the run on screen, read its change set
    /// again so the footprint grows as the agents edit. At most every [`LIVE_REFRESH`],
    /// and once more when the run has finished; the read runs off the UI thread.
    pub(crate) fn follow_live_run(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.team.run() else { return };
        let ours =
            self.ws.run.is_some() && run_dir(run).is_some_and(|d| same_dir(&d, &self.ws.root));
        if !ours || self.ws.changes_loading {
            return;
        }
        let due = self
            .ws
            .refreshed_at
            .is_none_or(|t| t.elapsed() >= LIVE_REFRESH);
        if due || run.finished() {
            self.ws.refreshed_at = Some(Instant::now());
            self.start_changes_load(cx);
        }
    }

    /// Back to the checkout the window was opened on, where it was left.
    pub(crate) fn back_home(&mut self, cx: &mut Context<Self>) {
        let home = self.home.clone();
        if let Some(id) = self
            .parked
            .iter()
            .find(|w| w.run.is_none() && same_dir(&w.root, &home))
            .map(|w| w.id)
        {
            self.switch_workspace(id, cx);
        }
    }

    /// `o`: the run on every level, or back to the checkout.
    pub(crate) fn toggle_run_view(&mut self, cx: &mut Context<Self>) {
        if self.viewing_run() {
            self.back_home(cx);
        } else {
            self.view_run(None, cx);
        }
    }

    /// The bar above a run workspace: whose work this is, and the way back.
    pub(crate) fn run_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let run = self.ws.run.as_ref()?;
        Some(
            div()
                .id("run-bar")
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_1()
                .bg(rgb(BAR_BG))
                .border_b_1()
                .border_color(rgb(DIVIDER))
                .text_sm()
                .cursor_pointer()
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                    this.back_home(cx);
                }))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(BAR_ACCENT))
                        .child("Agent run"),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(TEXT))
                        .child(run.task.clone()),
                )
                .children(
                    run.branch
                        .clone()
                        .map(|b| div().flex_none().text_xs().text_color(rgb(FAINT)).child(b)),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(FAINT))
                        .child("read-only · [ ] agents · o back to your checkout"),
                )
                .into_any_element(),
        )
    }
}
