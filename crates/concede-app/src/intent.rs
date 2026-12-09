//! `i`: start an agent from the map (close-the-loop step 5, ADR 0031). Select a project at
//! Level 1 or a type or member at Level 3, press `i`, type what you want, press Enter. The
//! run starts on a thread of its own (`concede_core::MapRun`); once its folder exists the
//! app opens it as a read-only workspace (ADR 0028) and the map follows the agent's edits.
//!
//! The prompt owns the keyboard while open: the root's key context becomes
//! `ConcedeIntent`, where no map key is bound, so every key reaches [`IntentPrompt::key`].

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use concede_core::{AgentKind, MapRun, MapRunEnd, NodeTarget};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Styled, div,
    px, rgb,
};

use crate::map_view::MapState;
use crate::team_view::Notice;
use crate::workspace::ZoomLevel;
use crate::{ACCENT, ConcedeRoot, DIVIDER, FAINT, MUTED, PANEL, TEXT, View};

/// The open prompt.
#[derive(Debug, Clone)]
pub(crate) struct IntentPrompt {
    pub(crate) text: String,
    pub(crate) target: Option<NodeTarget>,
    pub(crate) agent: AgentKind,
    /// Run in the checkout instead of a worktree of its own.
    pub(crate) here: bool,
}

/// What a key did to the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptKey {
    Ignored,
    Changed,
    Submit,
    Cancel,
}

impl IntentPrompt {
    /// Apply a key: `key` is GPUI's key name, `typed` the text it produces (if any).
    /// Tab switches the agent, shift-Tab worktree / checkout.
    pub(crate) fn key(&mut self, key: &str, typed: Option<&str>, shift: bool) -> PromptKey {
        match key {
            "escape" => PromptKey::Cancel,
            "enter" if self.text.trim().is_empty() => PromptKey::Ignored,
            "enter" => PromptKey::Submit,
            "tab" if shift => {
                self.here = !self.here;
                PromptKey::Changed
            }
            "tab" => {
                self.agent = self.agent.other();
                PromptKey::Changed
            }
            "backspace" => {
                if self.text.pop().is_some() {
                    PromptKey::Changed
                } else {
                    PromptKey::Ignored
                }
            }
            "space" => {
                self.text.push(' ');
                PromptKey::Changed
            }
            _ => match typed.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
                Some(text) => {
                    self.text.push_str(text);
                    PromptKey::Changed
                }
                None => PromptKey::Ignored,
            },
        }
    }
}

/// What the run's thread tells the window.
pub(crate) enum RunMessage {
    /// The run's folder exists; its stream is about to grow.
    Begun {
        id: String,
    },
    // Boxed: the outcome is large and the other message is a name.
    Ended(Box<Result<MapRunEnd, String>>),
}

/// Runs started from the map: the channel their threads report on, and the one to open.
pub(crate) struct MapRuns {
    tx: Sender<RunMessage>,
    rx: Receiver<RunMessage>,
    /// A run is under way (one at a time).
    pub(crate) running: bool,
    /// Open this run's workspace as soon as the team watch has read its first lines.
    pub(crate) open_when_seen: Option<String>,
    /// The agent to offer first, once known (looking at PATH is disk work).
    pub(crate) default_agent: Option<AgentKind>,
    /// Where the user was when they started it: the run's workspace opens there.
    pub(crate) place: Option<crate::live::MapPlace>,
}

impl Default for MapRuns {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            running: false,
            open_when_seen: None,
            default_agent: None,
            place: None,
        }
    }
}

/// One line saying how a run ended, for the team panel.
pub(crate) fn end_notice(end: &Result<MapRunEnd, String>) -> Notice {
    match end {
        Err(error) => Notice::problem(format!("The agent couldn't start: {error}")),
        Ok(end) if end.is_error => Notice::problem("The agent's run ended with an error."),
        Ok(end) => {
            if let Some(commit) = &end.outcome.committed {
                let short = &commit.as_str()[..7.min(commit.as_str().len())];
                Notice::news(format!(
                    "Done: committed {short} on {} (git merge it to keep it).",
                    end.session.paths.branch
                ))
            } else if end.session.here {
                Notice::news("Done: its edits are in your checkout, uncommitted.")
            } else if let Some(error) = &end.outcome.commit_error {
                Notice::problem(format!("Done, but committing failed: {error}"))
            } else {
                Notice::news("Done: the agent changed nothing.")
            }
        }
    }
}

impl ConcedeRoot {
    /// Find out which agent to offer, off the UI thread (it looks at PATH).
    pub(crate) fn start_agent_check(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let agent = cx
                .background_executor()
                .spawn(async move { concede_core::choose_agent() })
                .await;
            let _ = this.update(cx, |this, _| this.map_runs.default_agent = Some(agent));
        })
        .detach();
    }

    /// What `i` points the agent at: the Level 3 selection, else the component zoomed into
    /// or the Level 1 selection.
    fn intent_target(&self) -> Option<NodeTarget> {
        let arch = self.ws.arch();
        let box_target = |i: usize| {
            let arch = arch?;
            let node = arch.nodes.get(i)?;
            match node.members.as_slice() {
                [only] => arch
                    .components
                    .components
                    .get(*only)
                    .map(NodeTarget::from_component),
                _ => Some(NodeTarget {
                    kind: "project group".to_owned(),
                    name: node.name.clone(),
                    short: node.name.clone(),
                    component: None,
                    location: None,
                    uses: Vec::new(),
                }),
            }
        };
        match self.ws.zoom {
            ZoomLevel::Structure | ZoomLevel::Code => {
                let component = self
                    .ws
                    .component
                    .and_then(|i| arch?.nodes.get(i))
                    .map(|n| n.name.as_str());
                let node = (!self.ws.map_selected.is_empty())
                    .then(|| self.ws.structure()?.node(&self.ws.map_selected))
                    .flatten();
                match node {
                    Some(node) => Some(match self.ws.code_map() {
                        Some(map) => NodeTarget::from_node(node, component).with_uses(map),
                        None => NodeTarget::from_node(node, component),
                    }),
                    None => self.ws.component.and_then(box_target),
                }
            }
            ZoomLevel::Architecture | ZoomLevel::Story => self
                .ws
                .arch_selected
                .and_then(|pos| arch?.order.get(pos).copied())
                .and_then(box_target),
            ZoomLevel::Portfolio => None,
        }
    }

    /// `i`: open the prompt on the map, in your checkout (a run's workspace is read-only).
    pub(crate) fn open_intent(&mut self, cx: &mut Context<Self>) {
        if self.ws.view != View::Map
            || self.ws.code.is_some()
            || !matches!(self.ws.map, MapState::Ready(_))
        {
            return;
        }
        if self.viewing_run() {
            self.team.notice = Some(Notice::news(
                "Agents start from your checkout: o to go back, then i.",
            ));
            self.team.shown = true;
            cx.notify();
            return;
        }
        if self.map_runs.running {
            self.team.notice = Some(Notice::news("An agent is already running; wait for it."));
            self.team.shown = true;
            cx.notify();
            return;
        }
        self.intent = Some(IntentPrompt {
            text: String::new(),
            target: self.intent_target(),
            agent: self.map_runs.default_agent.unwrap_or(AgentKind::Fake),
            here: false,
        });
        cx.notify();
    }

    /// A key while the prompt is open.
    pub(crate) fn intent_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(prompt) = self.intent.as_mut() else {
            return;
        };
        let stroke = &ev.keystroke;
        let m = stroke.modifiers;
        if (m.control || m.platform) && stroke.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                prompt.text.push_str(&text.replace(['\r', '\n'], " "));
                cx.notify();
            }
            return;
        }
        if m.control || m.platform || (m.alt && stroke.key_char.is_none()) {
            return;
        }
        // A key pressed by a script carries no text; a single letter stands for itself.
        let typed = stroke.key_char.clone().or_else(|| {
            (stroke.key.chars().count() == 1).then(|| {
                if m.shift {
                    stroke.key.to_uppercase()
                } else {
                    stroke.key.clone()
                }
            })
        });
        match prompt.key(&stroke.key, typed.as_deref(), m.shift) {
            PromptKey::Ignored => {}
            PromptKey::Changed => cx.notify(),
            PromptKey::Cancel => {
                self.intent = None;
                cx.notify();
            }
            PromptKey::Submit => {
                if let Some(prompt) = self.intent.take() {
                    self.start_map_run(prompt);
                }
                cx.notify();
            }
        }
    }

    /// Start the run on a thread of its own: an agent works for minutes, which would tie
    /// up one of the background executor's few threads.
    fn start_map_run(&mut self, prompt: IntentPrompt) {
        let start = MapRun {
            intent: prompt.text.trim().to_owned(),
            target: prompt.target,
            agent: prompt.agent,
            here: prompt.here,
            pace: concede_core::fake_pace(),
        };
        let root: PathBuf = self.home.clone();
        let tx = self.map_runs.tx.clone();
        self.map_runs.running = true;
        self.map_runs.place = Some(crate::live::MapPlace::of(&self.ws));
        self.team.notice = Some(Notice::news(format!(
            "Starting the {}…",
            start.agent.label()
        )));
        self.team.shown = true;
        let spawned = std::thread::Builder::new()
            .name("concede-agent".to_owned())
            .spawn(move || {
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
                let end = start.run(&root, &stamp, |session| {
                    let _ = tx.send(RunMessage::Begun {
                        id: session.id.clone(),
                    });
                });
                let _ = tx.send(RunMessage::Ended(Box::new(end)));
            });
        if let Err(error) = spawned {
            self.map_runs.running = false;
            self.team.notice = Some(Notice::problem(format!(
                "The agent couldn't start: {error}"
            )));
        }
    }

    /// Hear from the run's thread (called by the live tick).
    pub(crate) fn drain_map_runs(&mut self, cx: &mut Context<Self>) {
        while let Ok(message) = self.map_runs.rx.try_recv() {
            match message {
                RunMessage::Begun { id } => {
                    self.map_runs.open_when_seen = Some(id);
                    self.team.notice = None;
                }
                RunMessage::Ended(end) => {
                    self.map_runs.running = false;
                    self.map_runs.open_when_seen = None;
                    self.team.notice = Some(end_notice(&end));
                    self.team.shown = true;
                }
            }
            cx.notify();
        }
    }

    /// The team watch read a run: if it's the one just started from the map and it says
    /// where it works, open it on every level.
    pub(crate) fn open_started_run(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.map_runs.open_when_seen.as_deref() else {
            return;
        };
        let Some(tail) = self.team.tail.as_ref() else {
            return;
        };
        let ours = tail.path.file_stem().and_then(|s| s.to_str()) == Some(id);
        if ours && crate::run_view::run_dir(&tail.run).is_some() {
            self.map_runs.open_when_seen = None;
            self.view_run(None, cx);
        }
    }

    /// The prompt, floating over the top of the map.
    pub(crate) fn intent_overlay(&self) -> Option<AnyElement> {
        let prompt = self.intent.as_ref()?;
        let target = match &prompt.target {
            Some(target) => target.label(),
            None => "nothing selected".to_owned(),
        };
        let agent = match (prompt.agent, self.map_runs.default_agent) {
            (AgentKind::Claude, Some(AgentKind::Fake)) => "Claude Code (not found?)",
            (agent, _) => agent.label(),
        };
        let place = if prompt.here {
            "in your checkout"
        } else {
            "in its own worktree"
        };
        let chip = |text: String, color: u32| {
            div()
                .flex_none()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(DIVIDER))
                .text_xs()
                .text_color(rgb(color))
                .child(text)
        };
        Some(
            div()
                .absolute()
                .top_3()
                .left(px(80.0))
                .right(px(80.0))
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(ACCENT))
                .rounded_lg()
                .shadow_lg()
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child("Agent on"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(rgb(TEXT))
                                .child(target),
                        )
                        .child(chip(agent.to_owned(), ACCENT))
                        .child(chip(place.to_owned(), MUTED)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(crate::BG))
                        .child(div().text_color(rgb(FAINT)).child("›"))
                        .child(div().text_color(rgb(TEXT)).child(prompt.text.clone()))
                        .child(div().w(px(2.0)).h(px(16.0)).bg(rgb(ACCENT))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(FAINT))
                        .child("⏎ start · esc cancel · tab agent · ⇧tab worktree / checkout"),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> IntentPrompt {
        IntentPrompt {
            text: String::new(),
            target: None,
            agent: AgentKind::Fake,
            here: false,
        }
    }

    #[test]
    fn typing_editing_and_the_toggles() {
        let mut p = prompt();
        assert_eq!(p.key("enter", None, false), PromptKey::Ignored, "empty");
        assert_eq!(p.key("a", Some("A"), true), PromptKey::Changed);
        p.key("space", None, false);
        p.key("b", Some("b"), false);
        assert_eq!(p.text, "A b");
        assert_eq!(p.key("backspace", None, false), PromptKey::Changed);
        assert_eq!(p.text, "A ");
        assert_eq!(p.key("f5", None, false), PromptKey::Ignored);
        assert_eq!(p.key("tab", None, false), PromptKey::Changed);
        assert_eq!(p.agent, AgentKind::Claude);
        p.key("tab", None, true);
        assert!(p.here);
        assert_eq!(p.key("enter", None, false), PromptKey::Submit);
        assert_eq!(p.key("escape", None, false), PromptKey::Cancel);
    }

    #[test]
    fn a_failed_start_says_why() {
        assert_eq!(
            end_notice(&Err("no git".to_owned())),
            Notice::problem("The agent couldn't start: no git")
        );
    }
}
