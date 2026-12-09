//! A run from start to finish (ADR 0027, 0029): the worktree and branch it works in, the
//! saved stream, following the agent, committing what it left and removing what carries no
//! work. The CLI prints along the way; the app (step D) will start one the same way.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::agent_team::{ClaudeCommand, Team};
use crate::change_store::{ChangeStore, WorktreeCleanup};
use crate::concede::Concede;
use crate::error::{Error, Result};
use crate::git::GitCli;
use crate::model::CommitId;

use super::files::*;
use super::process::*;
use super::stream::*;

/// One run, prepared: where it works and the command that starts it.
#[derive(Debug, Clone)]
pub struct RunSession {
    pub id: String,
    pub task: String,
    pub paths: RunPaths,
    /// Works in the checkout itself (`--here`) instead of its own worktree and branch.
    pub here: bool,
    /// Where the agent runs: the worktree, or the checkout with `here`.
    pub workdir: PathBuf,
    pub command: ClaudeCommand,
    /// The team, as one line (`pair: coder, reviewer`).
    pub team: String,
    /// The commit it starts from: the worktree is checked out from it, and cleanup only
    /// removes a worktree whose branch still points at it. `None` before the first commit.
    pub base: Option<CommitId>,
}

/// What [`RunSession::finish`] did after the agent stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOutcome {
    /// The commit Concede made on the run's branch.
    pub committed: Option<CommitId>,
    /// New files in that commit that no edit tool wrote: made by commands (`dotnet new`).
    pub by_commands: usize,
    /// Committing failed; the work is uncommitted in the worktree.
    pub commit_error: Option<String>,
    /// Cleaning up was tried (nothing was committed): what happened.
    pub cleanup: Option<Cleanup>,
}

/// The result of trying to remove a run's worktree and branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cleanup {
    /// Removed, or kept and why ([`WorktreeCleanup`]).
    Done(WorktreeCleanup),
    /// No start commit to compare with (a repository without commits): kept.
    NoBase,
    Failed(String),
}

impl Cleanup {
    pub fn removed(&self) -> bool {
        *self == Cleanup::Done(WorktreeCleanup::Removed)
    }
}

impl RunSession {
    /// Prepare a run of `task` with `team` in the repository at `root`. `timestamp`
    /// (`YYYYMMDD-HHMMSS`) makes the id. Sets the team's intent to the run's, so its
    /// decisions read as one story (ADR 0028).
    pub fn new<C: ChangeStore>(
        concede: &Concede<C>,
        task: &str,
        team: &mut Team,
        here: bool,
        timestamp: &str,
    ) -> Result<Self> {
        let root = concede.vcs().root().to_owned();
        // Named after the first line: a task from the map has its context below it.
        let id = run_id(task.lines().next().unwrap_or(task), timestamp);
        let paths = RunPaths::new(&root, &id);
        team.intent = Some(run_slug(&id).to_owned());
        let workdir = if here {
            root.clone()
        } else {
            paths.worktree.clone()
        };
        let command = team.command(task, &workdir, &duplicate_memory(&root, &workdir));
        Ok(Self {
            id,
            task: task.to_owned(),
            paths,
            here,
            workdir,
            command,
            team: team.summary(),
            base: concede.vcs().head()?,
        })
    }

    /// Create the run's folders and, unless `here`, its worktree and branch.
    pub fn begin<C: ChangeStore>(&self, concede: &Concede<C>) -> Result<()> {
        self.paths.prepare().map_err(|source| Error::Io {
            path: self.paths.stream.clone(),
            source,
        })?;
        if !self.here {
            concede
                .vcs()
                .add_worktree(&self.paths.worktree, &self.paths.branch)?;
        }
        Ok(())
    }

    /// Start the agent with `runner`, save its stream after a header line and call
    /// `on_event` for each moment worth showing. When it fails before finishing (`claude`
    /// missing, an early exit), the worktree is removed if it carries no work and the error
    /// returned.
    pub fn follow<C: ChangeStore>(
        &self,
        concede: &Concede<C>,
        runner: &dyn AgentRunner,
        on_event: impl FnMut(&Run, &RunEvent),
    ) -> Result<Run> {
        let started = (|| {
            let io = |source| Error::Io {
                path: self.paths.stream.clone(),
                source,
            };
            let mut save = File::create(&self.paths.stream).map_err(io)?;
            let branch = (!self.here).then_some(self.paths.branch.as_str());
            let mut header = RunHeader::new(&self.task, &self.team, branch);
            header.base = self.base.as_ref().map(|c| c.to_string());
            writeln!(save, "{}", header.to_line()).map_err(io)?;
            follow_run(runner, &self.command, Some(save), on_event)
        })();
        if started.is_err() && !self.here {
            let _ = self.tidy(concede);
        }
        started
    }

    /// After the agent stopped: commit what it left on the run's branch (so `git diff` and
    /// `git merge` work) and tell a live viewer; if nothing was committed, remove the
    /// worktree and branch when they carry no work. Nothing to do with `here`.
    pub fn finish<C: ChangeStore>(&self, concede: &Concede<C>, run: &Run) -> RunOutcome {
        let mut outcome = RunOutcome::default();
        if self.here {
            return outcome;
        }
        let first = self.task.lines().next().unwrap_or(&self.task);
        let message = format!(
            "concede run: {}\n\nTeam: {}\nRun: {}",
            shorten(first, 72),
            self.team,
            self.id
        );
        let edited = run.files_edited();
        let commit = GitCli::open(&self.paths.worktree).and_then(|git| {
            // Every new file that isn't ignored is the run's: the worktree started clean.
            // That includes the decision log and files made by commands, which the edit
            // tools never saw.
            let new_files = git.untracked()?;
            let by_commands = new_files
                .iter()
                .filter(|f| !is_decision_log_file(f) && !edited.iter().any(|e| e == f.as_str()))
                .count();
            Ok((git.commit_changes(&message, &new_files)?, by_commands))
        });
        match commit {
            Ok((Some(id), by_commands)) => {
                // The agents' stream stopped growing when they finished; without this line a
                // live viewer would read the still-uncommitted worktree once and call the
                // work uncommitted forever.
                if let Ok(mut stream) = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&self.paths.stream)
                {
                    let _ = writeln!(stream, "{}", committed_line(id.as_str()));
                }
                outcome.committed = Some(id);
                outcome.by_commands = by_commands;
            }
            Ok((None, _)) => outcome.cleanup = Some(self.tidy(concede)),
            Err(error) => {
                outcome.commit_error = Some(error.to_string());
                outcome.cleanup = Some(self.tidy(concede));
            }
        }
        outcome
    }

    /// Remove the worktree and branch if they carry no work.
    fn tidy<C: ChangeStore>(&self, concede: &Concede<C>) -> Cleanup {
        tidy_run(concede, &self.paths, self.base.as_ref())
    }
}

fn tidy_run<C: ChangeStore>(
    concede: &Concede<C>,
    paths: &RunPaths,
    base: Option<&CommitId>,
) -> Cleanup {
    let Some(base) = base else {
        return Cleanup::NoBase;
    };
    match concede
        .vcs()
        .remove_empty_worktree(&paths.worktree, &paths.branch, base)
    {
        Ok(done) => Cleanup::Done(done),
        Err(error) => Cleanup::Failed(error.to_string()),
    }
}

/// Start `command` with `runner`, append each stream line to `save`, fold it into a [`Run`]
/// and call `on_event` for what is worth showing. An agent that exits unsuccessfully
/// before its result line is an error carrying its stderr.
pub fn follow_run(
    runner: &dyn AgentRunner,
    command: &ClaudeCommand,
    mut save: Option<File>,
    mut on_event: impl FnMut(&Run, &RunEvent),
) -> Result<Run> {
    let io = |source| Error::Io {
        path: PathBuf::from(&command.program),
        source,
    };
    let mut process = runner.start(command).map_err(io)?;
    let mut run = Run::new();
    while let Some(line) = process.next_line() {
        let line = line.map_err(io)?;
        if let Some(file) = save.as_mut() {
            // A failed save shouldn't stop the run.
            let _ = file.write_all(line.as_bytes());
            if !line.ends_with('\n') {
                let _ = file.write_all(b"\n");
            }
        }
        for event in run.apply_line(&line) {
            on_event(&run, &event);
        }
    }
    let exit = process.finish().map_err(io)?;
    if !exit.success && run.result.is_none() {
        let stderr = exit.stderr.trim();
        return Err(Error::Agent(format!(
            "{} exited with {} before finishing{}",
            command.program,
            exit.code
                .map_or("a signal".to_owned(), |c| format!("code {c}")),
            if stderr.is_empty() {
                String::new()
            } else {
                format!(":\n{stderr}")
            }
        )));
    }
    Ok(run)
}

/// What `concede run --prune` did with one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pruned {
    /// Its stream changed in the last minutes and has no result: it may still be going.
    MaybeRunning,
    /// The stream doesn't say which commit it started from.
    UnknownBase,
    Cleanup(Cleanup),
}

/// How long a run without a result line counts as possibly still going.
const MAYBE_RUNNING: Duration = Duration::from_secs(300);

/// Remove the worktrees and branches of finished runs that carry no work; report on each
/// run worktree under `.concede/worktrees`, by id.
pub fn prune_runs<C: ChangeStore>(concede: &Concede<C>) -> Vec<(String, Pruned)> {
    let root = concede.vcs().root();
    let worktrees = root.join(crate::store::DATA_DIR).join("worktrees");
    let Ok(entries) = std::fs::read_dir(&worktrees) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    ids.sort();
    ids.into_iter()
        .map(|id| {
            let pruned = prune_one(concede, root, &id);
            (id, pruned)
        })
        .collect()
}

fn prune_one<C: ChangeStore>(concede: &Concede<C>, root: &Path, id: &str) -> Pruned {
    let paths = RunPaths::new(root, id);
    let recent = std::fs::metadata(&paths.stream)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < MAYBE_RUNNING));
    let mut run = Run::new();
    for line in std::fs::read_to_string(&paths.stream)
        .unwrap_or_default()
        .lines()
    {
        run.apply_line(line);
    }
    if run.result.is_none() && recent {
        return Pruned::MaybeRunning;
    }
    let base = run
        .header
        .as_ref()
        .and_then(|h| h.base.as_deref())
        .and_then(|b| CommitId::new(b).ok());
    match base {
        Some(base) => Pruned::Cleanup(tidy_run(concede, &paths, Some(&base))),
        None => Pruned::UnknownBase,
    }
}

/// `text` cut to `max` characters, with `…` when cut.
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_team::TeamFile;
    use crate::git::tests::TestRepo;

    /// A runner whose "agent" runs `act` in the run's folder, then streams `lines`.
    struct Scripted {
        act: fn(&Path),
        lines: Vec<String>,
        exit_ok: bool,
    }

    struct ScriptedProcess {
        lines: std::vec::IntoIter<String>,
        exit_ok: bool,
    }

    impl AgentRunner for Scripted {
        fn start(&self, command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>> {
            (self.act)(&command.cwd);
            Ok(Box::new(ScriptedProcess {
                lines: self.lines.clone().into_iter(),
                exit_ok: self.exit_ok,
            }))
        }
    }

    impl AgentProcess for ScriptedProcess {
        fn next_line(&mut self) -> Option<std::io::Result<String>> {
            self.lines.next().map(Ok)
        }
        fn finish(&mut self) -> std::io::Result<RunExit> {
            Ok(RunExit {
                success: self.exit_ok,
                code: Some(if self.exit_ok { 0 } else { 3 }),
                stderr: "boom".to_owned(),
            })
        }
    }

    const RESULT: &str =
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#;

    fn setup() -> (TestRepo, Concede) {
        let repo = TestRepo::new();
        repo.write("a.txt", "one\n");
        repo.commit_all("base");
        let concede = Concede::open(repo.path()).unwrap();
        (repo, concede)
    }

    fn session(concede: &Concede, task: &str) -> RunSession {
        let mut team = TeamFile::default().resolve(&Default::default()).unwrap();
        RunSession::new(concede, task, &mut team, false, "20261208-120000").unwrap()
    }

    #[test]
    fn a_run_commits_files_made_by_commands_and_records_the_commit() {
        let (repo, concede) = setup();
        let session = session(&concede, "make a file");
        session.begin(&concede).unwrap();
        assert!(session.paths.worktree.join("a.txt").exists());
        let runner = Scripted {
            act: |dir| std::fs::write(dir.join("made.txt"), "made\n").unwrap(),
            lines: vec![RESULT.to_owned()],
            exit_ok: true,
        };
        let mut events = 0;
        let run = session
            .follow(&concede, &runner, |_, _| events += 1)
            .unwrap();
        assert!(run.result.is_some());
        let outcome = session.finish(&concede, &run);
        let commit = outcome.committed.clone().expect("committed");
        assert_eq!(outcome.by_commands, 1);
        assert_eq!(outcome.cleanup, None);
        let shown = repo.git(&["show", &format!("{}:made.txt", session.paths.branch)]);
        assert_eq!(shown, "made");
        // The stream starts with the header and ends saying it was committed.
        let stream = std::fs::read_to_string(&session.paths.stream).unwrap();
        let mut replay = Run::new();
        for line in stream.lines() {
            replay.apply_line(line);
        }
        let header = replay.header.expect("header");
        assert_eq!(header.base, session.base.as_ref().map(|c| c.to_string()));
        assert!(
            stream
                .trim_end()
                .ends_with(&committed_line(commit.as_str()))
        );
        // Prune keeps it: its branch has work.
        let pruned = prune_runs(&concede);
        assert_eq!(
            pruned,
            [(
                session.id.clone(),
                Pruned::Cleanup(Cleanup::Done(WorktreeCleanup::HasCommits))
            )]
        );
    }

    #[test]
    fn a_run_that_changes_nothing_leaves_nothing_behind() {
        let (repo, concede) = setup();
        let session = session(&concede, "do nothing");
        session.begin(&concede).unwrap();
        let runner = Scripted {
            act: |_| {},
            lines: vec![RESULT.to_owned()],
            exit_ok: true,
        };
        let run = session.follow(&concede, &runner, |_, _| {}).unwrap();
        let outcome = session.finish(&concede, &run);
        assert_eq!(outcome.committed, None);
        assert!(outcome.cleanup.as_ref().is_some_and(Cleanup::removed));
        assert!(!session.paths.worktree.exists());
        assert!(!repo.git(&["branch", "--list"]).contains("concede/"));
    }

    #[test]
    fn an_early_failure_cleans_up_and_carries_stderr() {
        let (_repo, concede) = setup();
        let session = session(&concede, "fail early");
        session.begin(&concede).unwrap();
        let runner = Scripted {
            act: |_| {},
            lines: Vec::new(),
            exit_ok: false,
        };
        let error = session.follow(&concede, &runner, |_, _| {}).unwrap_err();
        assert!(error.to_string().contains("boom"), "{error}");
        assert!(!session.paths.worktree.exists());
    }

    #[test]
    fn an_early_failure_keeps_work_already_done() {
        let (_repo, concede) = setup();
        let session = session(&concede, "half done");
        session.begin(&concede).unwrap();
        let runner = Scripted {
            act: |dir| std::fs::write(dir.join("half.txt"), "x\n").unwrap(),
            lines: Vec::new(),
            exit_ok: false,
        };
        assert!(session.follow(&concede, &runner, |_, _| {}).is_err());
        assert!(session.paths.worktree.join("half.txt").exists());
    }

    #[test]
    fn shorten_cuts_on_characters() {
        assert_eq!(shorten("short", 10), "short");
        assert_eq!(shorten("ééééé", 3), "éé…");
    }
}
