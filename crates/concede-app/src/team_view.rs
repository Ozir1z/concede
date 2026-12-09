//! The agent team, live (ADR 0027, step 4; live presence v1 of ADR 0021).
//!
//! Runs are started with `concede run` or from the map (`i`, see `intent`); the app watches
//! `.concede/runs/` and shows the newest one: a panel with each agent, what it is doing and
//! what it changed, and on the map a dot in each agent's colour on the projects it touched.
//! Polling reads only what was added, on the background executor, twice a second.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use concede_core::{
    AgentState, AgentStatus, RepoPath, Run, RunTail, StepKind, latest_run, run_line_counts,
};
use gpui::{AnyElement, Context, div, prelude::*, px, rgb};

use crate::arch_view::ArchModel;
use crate::{ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, ROW_HOVER, TEXT};

/// While a run is live, its files' line counts are read again at most this often.
const COUNT_EVERY: Duration = Duration::from_secs(2);
const ADDED: u32 = 0x87d787;
const REMOVED: u32 = 0xd7875f;
/// How often the runs folder is checked.
const POLL: Duration = Duration::from_millis(500);
/// A run whose file grew this recently counts as live, and opens the panel by itself.
const LIVE_FOR: Duration = Duration::from_secs(30);
const PANEL_WIDTH: f32 = 320.0;

/// One colour per agent, the lead first; the same order as the CLI's (ANSI 256 there,
/// these exact hex). Deliberately skips the amber/gold band: the change heat is amber
/// (`heat::WARM`), so an amber agent dot next to a Level 1 box read as heat (run-overlay
/// follow-up). Grey lead, then blue, green, magenta, violet, red.
pub(crate) const AGENT_COLORS: [u32; 6] =
    [0xd0d0d0, 0x5fafff, 0x87d787, 0xd787d7, 0xaf87ff, 0xff5f5f];
const LIVE: u32 = 0x87d787;
const FAILED: u32 = 0xd7625f;
/// Behind an expanded agent.
const EXPANDED_BG: u32 = 0x2b2b31;
/// How many of an expanded agent's newest steps show.
const SHOWN_STEPS: usize = 20;
/// A report longer than this is cut, with the rest in the run file.
const REPORT_CHARS: usize = 360;

pub(crate) fn agent_color(index: usize) -> u32 {
    AGENT_COLORS[index % AGENT_COLORS.len()]
}

/// The newest run and whether its panel shows.
#[derive(Debug, Default)]
pub(crate) struct TeamWatch {
    pub(crate) tail: Option<RunTail>,
    /// The panel is open.
    pub(crate) shown: bool,
    /// The user closed it for this run: don't open it again by itself.
    hidden_for: Option<PathBuf>,
    /// The agent whose details are open (an index into the run's agents).
    pub(crate) expanded: Option<usize>,
    /// Lines added and removed per changed file, versus where the run started.
    counts: HashMap<String, (u32, u32)>,
    /// When `counts` was last read.
    counted_at: Option<Instant>,
    /// The snapshot tokens for the panel were applied (they wait for the first run).
    snapshot_done: bool,
    /// A one-line message in the panel (e.g. the run's worktree is gone).
    pub(crate) notice: Option<Notice>,
    /// The runs folder has been checked at least once.
    pub(crate) polled: bool,
}

/// A message in the agent panel: news, or a problem (shown in red).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) text: String,
    pub(crate) problem: bool,
}

impl Notice {
    pub(crate) fn news(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            problem: false,
        }
    }

    pub(crate) fn problem(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            problem: true,
        }
    }
}

impl TeamWatch {
    pub(crate) fn run(&self) -> Option<&Run> {
        self.tail.as_ref().map(|t| &t.run)
    }

    /// The run is still being written.
    pub(crate) fn is_live(&self) -> bool {
        self.tail.as_ref().is_some_and(|t| {
            !t.run.finished()
                && t.last_growth
                    .and_then(|g| SystemTime::now().duration_since(g).ok())
                    .is_some_and(|age| age < LIVE_FOR)
        })
    }

    /// A newer state of the run arrived.
    fn update(&mut self, tail: RunTail) {
        let new_run = self.tail.as_ref().is_none_or(|t| t.path != tail.path);
        if new_run {
            self.hidden_for = None;
            self.expanded = None;
            self.counts.clear();
            self.counted_at = None;
            self.notice = None;
        }
        self.tail = Some(tail);
        if self.is_live() && self.hidden_for.is_none() {
            self.shown = true;
        }
    }

    /// Whether a fresh poll should read the line counts again: not more than every
    /// [`COUNT_EVERY`] while live, but always once more when the run has finished.
    fn wants_counts(&self) -> bool {
        self.counted_at.is_none_or(|t| t.elapsed() >= COUNT_EVERY)
    }

    fn set_counts(&mut self, counts: LineCounts) {
        self.counts = counts.into_iter().map(|(f, a, r)| (f, (a, r))).collect();
        self.counted_at = Some(Instant::now());
    }

    /// The agent the map is narrowed to: the one whose details are open (ADR 0028).
    pub(crate) fn focus(&self) -> Option<usize> {
        self.expanded
    }

    /// The agents of the newest run that touched any of `paths`, as (agent, changed rather
    /// than only read); only the focused agent while one is.
    pub(crate) fn agents_on<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(usize, bool)> {
        let Some(run) = self.run() else {
            return Vec::new();
        };
        let paths: Vec<&str> = paths.into_iter().collect();
        let mut out = Vec::new();
        for (i, agent) in run.agents.iter().enumerate() {
            if self.focus().is_some_and(|f| f != i) {
                continue;
            }
            let has = |list: &[String]| list.iter().any(|f| paths.contains(&f.as_str()));
            if has(&agent.edited) {
                out.push((i, true));
            } else if has(&agent.read) {
                out.push((i, false));
            }
        }
        out
    }

    /// The files the focused agent changed, while one is focused.
    pub(crate) fn focus_files(&self) -> Option<Vec<String>> {
        let agent = self.run()?.agents.get(self.focus()?)?;
        Some(agent.edited.clone())
    }

    /// A click on an agent: open its details, or close them when they're open.
    pub(crate) fn toggle_agent(&mut self, agent: usize) {
        self.expanded = (self.expanded != Some(agent)).then_some(agent);
    }

    /// `]` / `[`: focus the next or previous agent, going round through "everyone" (no
    /// focus) between the last agent and the lead. Shows the panel, the focus's legend.
    pub(crate) fn step_focus(&mut self, forward: bool) {
        let Some(n) = self.run().map(|r| r.agents.len()).filter(|&n| n > 0) else {
            return;
        };
        // Positions 0..n are the agents, n is "everyone".
        let at = self.expanded.unwrap_or(n);
        let next = if forward {
            (at + 1) % (n + 1)
        } else {
            (at + n) % (n + 1)
        };
        self.expanded = (next < n).then_some(next);
        self.shown = true;
        self.hidden_for = None;
    }

    /// `w`: show or hide the panel.
    pub(crate) fn toggle(&mut self) {
        self.shown = !self.shown;
        self.hidden_for = match (&self.tail, self.shown) {
            (Some(t), false) => Some(t.path.clone()),
            _ => None,
        };
    }
}

/// Check the runs folder once: the newest run, read on from where `tail` stopped. `None`
/// when nothing changed. Blocking (file reads): run on the background executor.
fn poll(root: &Path, tail: Option<RunTail>) -> Option<RunTail> {
    let latest = latest_run(root)?;
    let mut tail = match tail {
        Some(t) if t.path == latest => t,
        _ => RunTail::new(&latest),
    };
    match tail.poll() {
        Ok(true) => Some(tail),
        _ => None,
    }
}

/// Per file: lines added and removed.
type LineCounts = Vec<(String, u32, u32)>;

/// A fresh poll, and the run's line counts when `count` asks for them (or the run has
/// just finished). Blocking: file reads and git.
fn poll_and_count(
    root: &Path,
    tail: Option<RunTail>,
    count: bool,
) -> Option<(RunTail, Option<LineCounts>)> {
    let fresh = poll(root, tail)?;
    let counts = (count || fresh.run.finished())
        .then(|| run_line_counts(root, &fresh.run).ok())
        .flatten();
    Some((fresh, counts))
}

/// `+12 −3`, or nothing when unknown.
fn count_label(counts: Option<&(u32, u32)>) -> Option<AnyElement> {
    let &(added, removed) = counts?;
    Some(
        div()
            .flex()
            .flex_none()
            .gap_1()
            .text_xs()
            .child(div().text_color(rgb(ADDED)).child(format!("+{added}")))
            .child(div().text_color(rgb(REMOVED)).child(format!("−{removed}")))
            .into_any_element(),
    )
}

/// Per box, the agents that touched it: (agent index, changed rather than only read).
/// Only `focus` when set.
pub(crate) fn touches(
    run: &Run,
    arch: &ArchModel,
    focus: Option<usize>,
) -> Vec<Vec<(usize, bool)>> {
    let mut out: Vec<Vec<(usize, bool)>> = vec![Vec::new(); arch.nodes.len()];
    for (i, agent) in run.agents.iter().enumerate() {
        if focus.is_some_and(|f| f != i) {
            continue;
        }
        let files = agent.edited.iter().map(|f| (f, true));
        let reads = agent.read.iter().map(|f| (f, false));
        for (file, edited) in files.chain(reads) {
            let Some(node) = arch.node_of_path(file) else {
                continue;
            };
            match out[node].iter_mut().find(|(a, _)| *a == i) {
                Some(entry) => entry.1 |= edited,
                None => out[node].push((i, edited)),
            }
        }
    }
    out
}

/// Small dots in agents' colours: filled for a project an agent changed, a ring for one it
/// only read.
pub(crate) fn touch_dots(touched: &[(usize, bool)]) -> Option<AnyElement> {
    if touched.is_empty() {
        return None;
    }
    let dots = touched.iter().take(5).map(|&(agent, edited)| {
        let color = agent_color(agent);
        div()
            .size(px(8.0))
            .rounded_full()
            .border_1()
            .border_color(rgb(color))
            .when(edited, |d| d.bg(rgb(color)))
    });
    Some(
        div()
            .flex()
            .flex_none()
            .gap(px(3.0))
            .children(dots)
            .into_any_element(),
    )
}

fn tokens_label(tokens: u64) -> String {
    match tokens {
        0..1000 => tokens.to_string(),
        1000..1_000_000 => format!("{:.1}k", tokens as f64 / 1000.0),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

/// The agent's numbers on one line: `9 tool calls · 13.2k tokens · 18s` (the model is
/// already on the row).
fn stats_line(agent: &AgentState) -> String {
    let mut parts = Vec::new();
    if agent.tool_uses > 0 {
        let n = agent.tool_uses;
        parts.push(format!("{n} tool call{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(t) = agent.tokens {
        parts.push(format!("{} tokens", tokens_label(t)));
    }
    if let Some(ms) = agent.duration_ms {
        parts.push(match ms / 1000 {
            s @ 0..60 => format!("{s}s"),
            s => format!("{}m {}s", s / 60, s % 60),
        });
    }
    parts.join(" · ")
}

/// A file as its name, then its folder dimmed: the name stays readable when the row is
/// too narrow for the whole path.
fn file_name(path: &str) -> gpui::Div {
    let (dir, name) = match path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", path),
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .flex_none()
                .text_color(rgb(TEXT))
                .child(name.to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(rgb(FAINT))
                .child(dir.to_owned()),
        )
}

/// Paths inside the run's folder made relative to it: agents use absolute ones.
fn relative_to(text: &str, cwd: Option<&str>) -> String {
    match cwd.map(|d| d.trim_end_matches('/')) {
        Some(dir) if !dir.is_empty() => text.replace(&format!("{dir}/"), "").replace(dir, "."),
        _ => text.to_owned(),
    }
}

/// A step on one line: relative paths, and MCP tools as `concede: why`.
fn step_text(text: &str, cwd: Option<&str>) -> String {
    let first = text.lines().next().unwrap_or("");
    let first = match first.strip_prefix("mcp__") {
        Some(tool) => tool.replacen("__", ": ", 1),
        None => first.to_owned(),
    };
    let text = relative_to(&first, cwd);
    // An agent can still reach outside its worktree, into the checkout it came from.
    match cwd.and_then(|d| d.split_once("/.concede/worktrees/")) {
        Some((checkout, _)) => text.replace(&format!("{checkout}/"), "(checkout)/"),
        None => text,
    }
}

/// A report as plain text for a narrow panel: markdown emphasis and code marks dropped,
/// fences and blank lines removed, lines joined.
fn plain_report(text: &str, cwd: Option<&str>) -> String {
    // Agents name files by absolute path; inside the run's folder, relative says the same.
    relative_to(text, cwd)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .map(|l| l.replace("**", "").replace('`', ""))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Cut `text` to about `max` characters on a character boundary.
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_owned(),
    }
}

fn section_title(title: &str) -> gpui::Div {
    div()
        .pt_2()
        .text_xs()
        .text_color(rgb(MUTED))
        .child(title.to_owned())
}

fn short_model(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

/// The run's task words, from its file name (`20261205-000825-add-a-remove` → `add a remove`).
fn run_title(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let words = stem.splitn(3, '-').nth(2).unwrap_or(&stem);
    words.replace('-', " ")
}

impl ConcedeRoot {
    /// A row that opens the run's version of `file` at Level 4 when clicked.
    fn file_link(
        &self,
        id: impl Into<gpui::ElementId>,
        file: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let path = RepoPath::new(file).ok();
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_2()
            .px_1()
            .rounded_sm()
            .text_xs()
            .when(path.is_some(), |d| {
                d.cursor_pointer().hover(|s| s.bg(rgb(ROW_HOVER)))
            })
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                // Only the file opens, not the agent's row around it.
                cx.stop_propagation();
                if let Some(path) = path.clone() {
                    // The file in the run's own workspace, on every level (ADR 0028).
                    this.view_run(Some(path), cx);
                }
            }))
    }

    /// "View on the map" for the run, or the way back while viewing it (ADR 0028).
    fn view_run_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = if self.viewing_run() {
            "← back to your checkout · o"
        } else {
            "View this run on the map · o"
        };
        div()
            .id("team-view-run")
            .mt_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(DIVIDER))
            .text_xs()
            .text_color(rgb(TEXT))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(ROW_HOVER)))
            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_run_view(cx);
            }))
            .child(label)
            .into_any_element()
    }

    /// An expanded agent: its task, numbers, report, files, refusals and newest steps.
    fn agent_details(&self, run: &Run, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let agent = &run.agents[i];
        let report = if i == 0 {
            run.result.clone().or_else(|| agent.summary.clone())
        } else {
            agent.summary.clone()
        };
        let files = |title: &str, list: &[String], kind: &'static str, cx: &mut Context<Self>| {
            (!list.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .child(section_title(title))
                    .children(list.iter().take(12).enumerate().map(|(n, f)| {
                        self.file_link((kind, n), f, cx)
                            .child(file_name(f))
                            .children(
                                (kind == "agent-edited")
                                    .then(|| count_label(self.team.counts.get(f)))
                                    .flatten(),
                            )
                    }))
            })
        };
        let changed = files("Changed", &agent.edited, "agent-edited", cx);
        let read: Vec<String> = agent
            .read
            .iter()
            .filter(|f| !agent.edited.contains(f))
            .cloned()
            .collect();
        let read = files("Read", &read, "agent-read", cx);
        let refused = (!agent.denied.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title("Refused"))
                .children(agent.denied.iter().map(|what| {
                    let why = concede_core::denial_hint(what).unwrap_or("not in `allow`");
                    div()
                        .flex()
                        .flex_col()
                        .text_xs()
                        .child(
                            div()
                                .text_color(rgb(FAILED))
                                .child(cut(&step_text(what, run.cwd.as_deref()), 120)),
                        )
                        .child(div().pl_2().text_color(rgb(FAINT)).child(why))
                }))
        });
        let skip = agent.steps.len().saturating_sub(SHOWN_STEPS);
        let steps = (!agent.steps.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .child(section_title(&if skip > 0 {
                    format!("Last {SHOWN_STEPS} of {} steps", agent.steps.len())
                } else {
                    "Steps".to_owned()
                }))
                .children(agent.steps.iter().skip(skip).map(|step| {
                    let (mark, color) = match step.kind {
                        StepKind::Tool => ("·", MUTED),
                        StepKind::Said => ("›", TEXT),
                        StepKind::Denied => ("!", FAILED),
                    };
                    let text = step_text(&step.text, run.cwd.as_deref());
                    div()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .flex_none()
                                .w(px(8.0))
                                .text_color(rgb(color))
                                .child(mark),
                        )
                        .child(
                            div()
                                .text_color(rgb(color))
                                .truncate()
                                .child(cut(&text, 160)),
                        )
                }))
        });
        div()
            .flex()
            .flex_col()
            .pl(px(17.0))
            .pt_1()
            .gap_1()
            .when(!agent.task.is_empty(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .child(agent.task.clone()),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .child(stats_line(agent)),
            )
            .children(changed)
            .children(refused)
            .children(report.map(|r| {
                div()
                    .flex()
                    .flex_col()
                    .child(section_title("Report"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(cut(&plain_report(&r, run.cwd.as_deref()), REPORT_CHARS)),
                    )
            }))
            .children(read)
            .children(steps)
            .into_any_element()
    }

    /// `agent=` and `runfile=` snapshot tokens, once the first run is read.
    fn apply_team_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.team.snapshot_done {
            return;
        }
        self.team.snapshot_done = true;
        let Some(snap) = crate::snapshot::Snapshot::from_env() else {
            return;
        };
        if snap.agent.is_some() || snap.run_file.is_some() || snap.view_run {
            self.team.shown = true;
        }
        self.team.expanded = snap.agent;
        self.agent_focus_changed();
        let Some(run) = self.team.run().cloned() else {
            return;
        };
        if let Some(n) = snap.run_file {
            match run
                .files_edited()
                .get(n)
                .and_then(|f| RepoPath::new(f.clone()).ok())
            {
                Some(path) => self.view_run(Some(path), cx),
                None => eprintln!("concede: snapshot: the run has no changed file {n}"),
            }
        } else if snap.view_run {
            self.view_run(None, cx);
        }
    }

    /// Watch `.concede/runs/` for as long as the window lives.
    pub(crate) fn start_team_watch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                // The first check right away, so a run shows as the window opens.
                if !std::mem::take(&mut first) {
                    cx.background_executor().timer(POLL).await;
                }
                let Ok((root, tail, count)) = this.update(cx, |this, _| {
                    let team = &this.team;
                    (this.home.clone(), team.tail.clone(), team.wants_counts())
                }) else {
                    break; // the window closed
                };
                let fresh = cx
                    .background_executor()
                    .spawn(async move { poll_and_count(&root, tail, count) })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.team.polled = true;
                    if let Some((tail, counts)) = fresh {
                        this.team.update(tail);
                        if let Some(counts) = counts {
                            this.team.set_counts(counts);
                        }
                        this.apply_team_snapshot(cx);
                        this.follow_live_run(cx);
                        this.open_started_run(cx);
                        if this.ws.run.is_some() {
                            this.update_sight();
                        }
                        cx.notify();
                    } else if this.team.shown {
                        // Ages ("12s ago") and the live dot change without new events.
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The panel beside the map, when it is open.
    pub(crate) fn team_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.team.shown {
            return None;
        }
        let panel = div()
            .id("team-panel")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(PANEL_WIDTH))
            .h_full()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(DIVIDER))
            .text_sm();
        let Some(tail) = &self.team.tail else {
            return Some(
                panel
                    .p_4()
                    .gap_2()
                    .child(div().text_color(rgb(TEXT)).child("Agents"))
                    .child(
                        div().text_color(rgb(MUTED)).child(
                            "No runs yet. Start one in a terminal:\nconcede run \"your task\"",
                        ),
                    )
                    .child(div().text_color(rgb(FAINT)).child("w hides this panel"))
                    .into_any_element(),
            );
        };
        let run = &tail.run;
        let live = self.team.is_live();
        let (state, state_color) = if live {
            ("live", LIVE)
        } else if run.is_error {
            ("failed", FAILED)
        } else if run.finished() {
            ("finished", MUTED)
        } else {
            ("stopped", MUTED)
        };
        let age = tail
            .last_growth
            .and_then(|g| SystemTime::now().duration_since(g).ok())
            .map(|d| match d.as_secs() {
                0..60 => format!("{}s ago", d.as_secs()),
                60..3600 => format!("{}m ago", d.as_secs() / 60),
                s => format!("{}h ago", s / 3600),
            })
            .unwrap_or_default();
        let header = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(rgb(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_color(rgb(TEXT)).child("Agents"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(rgb(state_color))
                            .child(div().size(px(7.0)).rounded_full().bg(rgb(state_color)))
                            .child(state),
                    )
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(rgb(FAINT)).child(age)),
            )
            .child(
                div().text_color(rgb(MUTED)).child(
                    run.header
                        .as_ref()
                        .map_or_else(|| run_title(&tail.path), |h| h.title().to_owned()),
                ),
            )
            .children(run.header.as_ref().map(|h| {
                div()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .truncate()
                    .child(match &h.branch {
                        Some(branch) => format!("{} · {branch}", h.team),
                        None => format!("{} · in the checkout", h.team),
                    })
            }))
            .child(self.view_run_button(cx))
            // On the run's own workspace: what it read and what it missed (ADR 0024).
            .children(
                self.ws
                    .sight
                    .as_ref()
                    .filter(|_| self.ws.run.is_some())
                    .map(|sight| {
                        let color = if sight.blind.is_empty() {
                            crate::sight::READ_COLOR
                        } else {
                            crate::sight::BLIND_COLOR
                        };
                        div()
                            .text_xs()
                            .text_color(rgb(color))
                            .child(sight.summary())
                    }),
            )
            .children(self.team.notice.clone().map(|n| {
                let color = if n.problem { FAILED } else { MUTED };
                div().text_xs().text_color(rgb(color)).child(n.text)
            }));

        let rows = run.agents.iter().enumerate().map(|(i, agent)| {
            let depth = agent.depth(run);
            let running = if i == 0 {
                !run.finished()
            } else {
                agent.status == AgentStatus::Running
            };
            let (mark, mark_color) = match (i, agent.status) {
                _ if running && live => ("●", LIVE),
                _ if running => ("○", MUTED),
                (0, _) if run.is_error => ("✗", FAILED),
                (0, _) => ("✓", MUTED),
                (_, AgentStatus::Done) => ("✓", MUTED),
                _ => ("✗", FAILED),
            };
            let detail = if running {
                agent.activity.clone().unwrap_or_else(|| agent.task.clone())
            } else if !agent.edited.is_empty() {
                let n = agent.edited.len();
                format!("changed {n} file{}", if n == 1 { "" } else { "s" })
            } else if !agent.denied.is_empty() {
                format!("refused {}", agent.denied.len())
            } else if i == 0 {
                "lead".to_owned()
            } else {
                agent.task.clone()
            };
            let color = agent_color(i);
            let open = self.team.expanded == Some(i);
            div()
                .id(("team-agent", i))
                .flex()
                .flex_col()
                .px_4()
                .py(px(6.0))
                .pl(px(16.0 + 14.0 * depth as f32))
                .border_b_1()
                .border_color(rgb(DIVIDER))
                .cursor_pointer()
                .when(open, |d| d.bg(rgb(EXPANDED_BG)))
                .when(!open, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.team.toggle_agent(i);
                    this.agent_focus_changed();
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().size(px(9.0)).rounded_full().bg(rgb(color)))
                        .child(div().text_color(rgb(TEXT)).child(agent.role.clone()))
                        .child(
                            div().text_xs().text_color(rgb(FAINT)).child(
                                agent
                                    .model
                                    .as_deref()
                                    .map(short_model)
                                    .unwrap_or("")
                                    .to_owned(),
                            ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(rgb(if running { MUTED } else { FAINT }))
                                .truncate()
                                .when(!open, |d| d.child(detail)),
                        )
                        .when(!agent.denied.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(FAILED))
                                    .child(format!("! {}", agent.denied.len())),
                            )
                        })
                        .child(div().text_color(rgb(mark_color)).child(mark)),
                )
                .when(open, |d| d.child(self.agent_details(run, i, cx)))
        });
        let changed = match run.files_edited().len() {
            0 => String::new(),
            1 => "1 file · ".to_owned(),
            n => format!("{n} files · "),
        };
        let cost = run.cost_usd.map(|c| format!("${c:.3}")).unwrap_or_default();
        let cost = format!("{changed}{cost}");
        let footer = div()
            .flex()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(rgb(DIVIDER))
            .text_xs()
            .text_color(rgb(FAINT))
            .child(cost)
            .child(div().flex_1())
            .child(if self.viewing_run() {
                "[ ] agents · o back · w hide"
            } else {
                "[ ] agents · o view · w hide"
            });

        Some(
            panel
                .child(header)
                .child(
                    div()
                        .id("team-agents")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(rows),
                )
                .child(footer)
                .on_click(cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.stop_propagation()))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: &str =
        include_str!("../../concede-core/tests/fixtures/claude-code/team-run.jsonl");

    #[test]
    fn reports_lose_markdown_and_the_runs_folder() {
        let report = "I changed **one** file:\n\n`/w/t/src/a.py`\n```py\nx = 1\n```\nDone.";
        assert_eq!(
            plain_report(report, Some("/w/t")),
            "I changed one file: src/a.py x = 1 Done."
        );
        assert_eq!(
            step_text("$ grep -rn x /w/t\nmore", Some("/w/t/")),
            "$ grep -rn x ."
        );
        assert_eq!(step_text("mcp__concede__why", None), "concede: why");
        assert_eq!(
            step_text(
                "$ find /r/.concede/worktrees/1-a/src /r/.concede -name x",
                Some("/r/.concede/worktrees/1-a")
            ),
            "$ find src (checkout)/.concede -name x"
        );
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_eq!(cut("abc", 3), "abc");
    }

    #[test]
    fn titles_come_from_the_file_name() {
        assert_eq!(
            run_title(Path::new(
                "/r/.concede/runs/20261205-000825-add-a-remove.jsonl"
            )),
            "add a remove"
        );
        assert_eq!(run_title(Path::new("odd.jsonl")), "odd");
    }

    #[test]
    fn a_finished_run_doesnt_open_the_panel_but_w_does() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("run.jsonl");
        std::fs::write(&path, PROBE).expect("write");
        let mut tail = RunTail::new(&path);
        tail.poll().expect("poll");
        let mut watch = TeamWatch::default();
        watch.update(tail);
        assert!(!watch.is_live(), "the probe run is finished");
        assert!(!watch.shown);
        watch.toggle();
        assert!(watch.shown);
    }

    #[test]
    fn a_live_run_opens_the_panel_until_closed() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("run.jsonl");
        let half: Vec<&str> = PROBE.lines().take(12).collect();
        std::fs::write(&path, half.join("\n") + "\n").expect("write");
        let mut tail = RunTail::new(&path);
        tail.poll().expect("poll");
        let mut watch = TeamWatch::default();
        watch.update(tail.clone());
        assert!(watch.is_live());
        assert!(watch.shown);
        watch.toggle();
        watch.update(tail);
        assert!(!watch.shown, "closing sticks for this run");
    }

    #[test]
    fn agent_keys_go_round_through_everyone() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("run.jsonl");
        std::fs::write(&path, PROBE).expect("write");
        let mut tail = RunTail::new(&path);
        tail.poll().expect("poll");
        let mut watch = TeamWatch::default();
        watch.step_focus(true);
        assert_eq!(watch.focus(), None, "no run, nothing to focus");
        watch.update(tail);
        let mut seen = Vec::new();
        for _ in 0..4 {
            watch.step_focus(true);
            seen.push(watch.focus());
        }
        assert_eq!(seen, [Some(0), Some(1), Some(2), None]);
        assert!(watch.shown, "the panel shows with the focus");
        watch.step_focus(false);
        assert_eq!(
            watch.focus(),
            Some(2),
            "back from everyone is the last agent"
        );
    }

    #[test]
    fn polling_picks_up_the_newest_run() {
        let dir = tempfile::tempdir().expect("dir");
        let runs = dir.path().join(".concede/runs");
        std::fs::create_dir_all(&runs).expect("mkdir");
        assert!(poll(dir.path(), None).is_none());
        std::fs::write(runs.join("1-a.jsonl"), PROBE).expect("write");
        let tail = poll(dir.path(), None).expect("a run");
        assert_eq!(tail.run.agents.len(), 3);
        assert!(poll(dir.path(), Some(tail)).is_none(), "nothing new");
    }
}
