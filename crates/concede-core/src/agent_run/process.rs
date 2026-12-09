//! Starting a run: [`ClaudeRunner`] starts `claude`, [`ReplayRunner`] replays a saved
//! stream at a chosen pace without touching files (tests, demos). The fake agent, which
//! does make its edits, is [`super::FakeRunner`].

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::agent_team::ClaudeCommand;

/// How a run's process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunExit {
    pub success: bool,
    pub code: Option<i32>,
    /// What it printed to stderr, for when it failed.
    pub stderr: String,
}

/// A started run: its stream, line by line, then how it ended.
pub trait AgentProcess: Send {
    /// The next stream line; `None` when the stream ended.
    fn next_line(&mut self) -> Option<std::io::Result<String>>;
    /// Wait for the process to end.
    fn finish(&mut self) -> std::io::Result<RunExit>;
}

/// Starts runs. Tests and demos replay saved streams instead of starting `claude`.
pub trait AgentRunner {
    fn start(&self, command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>>;
}

/// Starts the real `claude`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeRunner;

impl AgentRunner for ClaudeRunner {
    fn start(&self, command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>> {
        let mut child = Command::new(program_path(&command.program))
            .args(&command.args)
            .current_dir(&command.cwd)
            // The task is an argument; an open stdin makes claude wait for more.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    std::io::Error::new(
                        e.kind(),
                        format!(
                            "`{}` was not found: install Claude Code and sign in \
                             (see docs/capture.md)",
                            command.program
                        ),
                    )
                } else {
                    e
                }
            })?;
        let stdout = child.stdout.take().map(BufReader::new);
        // Read stderr on its own thread, so a chatty stderr can't fill its pipe and stall
        // the process while we are reading stdout.
        let stderr = child.stderr.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = pipe.read_to_string(&mut text);
                text
            })
        });
        Ok(Box::new(ClaudeProcess {
            child,
            stdout,
            stderr,
        }))
    }
}

/// On Windows, Rust looks only for `<program>.exe` on PATH, but an npm install of Claude Code
/// puts a `claude.cmd` there. Find either; elsewhere (or with a path given) use it as is.
fn program_path(program: &str) -> PathBuf {
    if !cfg!(windows) || program.contains(['/', '\\']) {
        return PathBuf::from(program);
    }
    let Some(path) = std::env::var_os("PATH") else {
        return PathBuf::from(program);
    };
    find_program(
        program,
        std::env::split_paths(&path),
        &["exe", "cmd", "bat"],
    )
    .unwrap_or_else(|| PathBuf::from(program))
}

/// Whether Claude Code's `claude` is on PATH (`claude.exe` / `.cmd` / `.bat` on Windows).
/// Looks at the disk: not on a UI thread.
pub fn claude_installed() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    if cfg!(windows) {
        find_program(
            "claude",
            std::env::split_paths(&path),
            &["exe", "cmd", "bat"],
        )
        .is_some()
    } else {
        std::env::split_paths(&path).any(|dir| dir.join("claude").is_file())
    }
}

/// The first `<dir>/<program>.<ext>` that is a file, trying every extension in each folder.
pub(super) fn find_program(
    program: &str,
    dirs: impl IntoIterator<Item = PathBuf>,
    extensions: &[&str],
) -> Option<PathBuf> {
    dirs.into_iter().find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(format!("{program}.{ext}")))
            .find(|candidate| candidate.is_file())
    })
}

struct ClaudeProcess {
    child: Child,
    stdout: Option<BufReader<ChildStdout>>,
    stderr: Option<JoinHandle<String>>,
}

impl AgentProcess for ClaudeProcess {
    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        let reader = self.stdout.as_mut()?;
        // Bytes, then a lossy conversion: one bad byte in a tool's output must not end the
        // run the way `read_line`'s "invalid UTF-8" error would.
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => None,
            Ok(_) => Some(Ok(String::from_utf8_lossy(&line).into_owned())),
            Err(e) => Some(Err(e)),
        }
    }

    fn finish(&mut self) -> std::io::Result<RunExit> {
        self.stdout = None;
        let status = self.child.wait()?;
        let stderr = self
            .stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        Ok(RunExit {
            success: status.success(),
            code: status.code(),
            stderr,
        })
    }
}

/// Dropped without [`AgentProcess::finish`] (reading its output failed, or the caller gave
/// up): stop the agent rather than leave it editing files with nobody watching.
impl Drop for ClaudeProcess {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Replays a saved stream instead of starting anything, optionally paced like a live run.
#[derive(Debug, Clone)]
pub struct ReplayRunner {
    pub path: PathBuf,
    /// Pause between lines.
    pub delay: Duration,
}

impl ReplayRunner {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_owned(),
            delay: Duration::ZERO,
        }
    }
}

impl AgentRunner for ReplayRunner {
    fn start(&self, _command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>> {
        let text = std::fs::read_to_string(&self.path)?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        Ok(Box::new(Replay {
            lines: lines.into_iter(),
            delay: self.delay,
        }))
    }
}

struct Replay {
    lines: std::vec::IntoIter<String>,
    delay: Duration,
}

impl AgentProcess for Replay {
    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        let line = self.lines.next()?;
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        Some(Ok(line))
    }

    fn finish(&mut self) -> std::io::Result<RunExit> {
        Ok(RunExit {
            success: true,
            code: Some(0),
            stderr: String::new(),
        })
    }
}
