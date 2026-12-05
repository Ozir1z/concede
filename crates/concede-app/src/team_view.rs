//! The agent team, live (ADR 0027, step 4; live presence v1 of ADR 0021).
//!
//! Runs are started with `concede run` (the app has no text input yet); the app watches
//! `.concede/runs/` and shows the newest one: a panel with each agent, what it is doing and
//! what it changed, and on the map a dot in each agent's colour on the projects it touched.
//! Polling reads only what was added, on the background executor, twice a second.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use concede_core::{AgentStatus, Run, RunTail, latest_run};
use gpui::{AnyElement, Context, div, prelude::*, px, rgb};

use crate::arch_view::ArchModel;
use crate::{ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, TEXT};

/// How often the runs folder is checked.
const POLL: Duration = Duration::from_millis(500);
/// A run whose file grew this recently counts as live, and opens the panel by itself.
const LIVE_FOR: Duration = Duration::from_secs(30);
const PANEL_WIDTH: f32 = 320.0;

/// One colour per agent, the lead first; the same order as the CLI's.
pub(crate) const AGENT_COLORS: [u32; 6] =
    [0xd0d0d0, 0xffaf00, 0x5fafff, 0x87d787, 0xd787d7, 0xff875f];
const LIVE: u32 = 0x87d787;
const FAILED: u32 = 0xd7625f;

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
        }
        self.tail = Some(tail);
        if self.is_live() && self.hidden_for.is_none() {
            self.shown = true;
        }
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

/// Per box, the agents that touched it: (agent index, changed rather than only read).
pub(crate) fn touches(run: &Run, arch: &ArchModel) -> Vec<Vec<(usize, bool)>> {
    let mut out: Vec<Vec<(usize, bool)>> = vec![Vec::new(); arch.nodes.len()];
    for (i, agent) in run.agents.iter().enumerate() {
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
    /// Watch `.concede/runs/` for as long as the window lives.
    pub(crate) fn start_team_watch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let Ok((root, tail)) = this.update(cx, |this, _| {
                    (this.ws.root.clone(), this.ws.team.tail.clone())
                }) else {
                    break; // the window closed
                };
                let fresh = cx
                    .background_executor()
                    .spawn(async move { poll(&root, tail) })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if let Some(tail) = fresh {
                        this.ws.team.update(tail);
                        cx.notify();
                    } else if this.ws.team.shown {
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
        if !self.ws.team.shown {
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
        let Some(tail) = &self.ws.team.tail else {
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
        let live = self.ws.team.is_live();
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
                        .map_or_else(|| run_title(&tail.path), |h| h.task.clone()),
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
            div()
                .flex()
                .flex_col()
                .px_4()
                .py_2()
                .pl(px(16.0 + 14.0 * depth as f32))
                .border_b_1()
                .border_color(rgb(DIVIDER))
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
                        .child(div().flex_1())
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
                .child(
                    div()
                        .pl(px(17.0))
                        .text_xs()
                        .text_color(rgb(if running { MUTED } else { FAINT }))
                        .truncate()
                        .child(detail),
                )
        });

        let files = run.files_edited();
        let changed =
            (!files.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_4()
                    .py_3()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Changed"))
                    .children(files.iter().take(12).map(|file| {
                        let who: Vec<usize> = run
                            .agents
                            .iter()
                            .enumerate()
                            .filter(|(_, a)| a.edited.contains(file))
                            .map(|(i, _)| i)
                            .collect();
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .children(who.into_iter().map(|i| {
                                div().size(px(7.0)).rounded_full().bg(rgb(agent_color(i)))
                            }))
                            .child(div().text_color(rgb(TEXT)).truncate().child(file.clone()))
                    }))
                    .when(files.len() > 12, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(rgb(FAINT))
                                .child(format!("and {} more", files.len() - 12)),
                        )
                    })
            });

        let cost = run.cost_usd.map(|c| format!("${c:.3}")).unwrap_or_default();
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
            .child("w hide");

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
                        .children(rows)
                        .children(changed),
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
