//! A run on disk and in git: where its stream, worktree and branch are, following a saved
//! stream as it grows ([`RunTail`]), and reading the files a run changed.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::change_store::{ChangeStore, DiffHunk};
use crate::git::GitCli;
use crate::model::{CommitId, RepoPath};

use super::stream::*;

/// The task words of a run id (`20261205-144832-add-a-remove` → `add-a-remove`): the run's
/// intent in the decision log.
pub fn run_slug(id: &str) -> &str {
    id.splitn(3, '-').nth(2).unwrap_or(id)
}

/// A run's id: a timestamp (`YYYYMMDD-HHMMSS`) and up to five words of the task, so runs
/// sort by time and read at a glance.
pub fn run_id(task: &str, timestamp: &str) -> String {
    let words: Vec<String> = task
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(str::to_ascii_lowercase)
        .collect();
    let slug = if words.is_empty() {
        "run".to_owned()
    } else {
        words.join("-")
    };
    format!("{timestamp}-{slug}")
}

/// Where a run keeps things, all under the repo's `.concede/` and ignored by git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPaths {
    /// The saved event stream.
    pub stream: PathBuf,
    /// The run's own working tree.
    pub worktree: PathBuf,
    /// Its branch.
    pub branch: String,
}

impl RunPaths {
    pub fn new(root: &Path, id: &str) -> Self {
        let data = root.join(crate::store::DATA_DIR);
        Self {
            stream: data.join("runs").join(format!("{id}.jsonl")),
            worktree: data.join("worktrees").join(id),
            branch: format!("concede/{id}"),
        }
    }

    /// Create the parent folders, each with a `.gitignore` of `*`, so runs and worktrees
    /// never show up as changes.
    pub fn prepare(&self) -> std::io::Result<()> {
        for path in [&self.stream, &self.worktree] {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
                let ignore = dir.join(".gitignore");
                if !ignore.exists() {
                    std::fs::write(ignore, "*\n")?;
                }
            }
        }
        Ok(())
    }
}

/// Where a run's files are: its worktree while it exists, else its branch.
struct RunPlace {
    branch: Option<String>,
    branch_tip: Option<CommitId>,
    /// The commit it started from.
    base: Option<CommitId>,
    workdir: Option<PathBuf>,
}

impl RunPlace {
    fn find(repo: &GitCli, run: &Run) -> crate::Result<Self> {
        let header = run.header.as_ref();
        let branch = header.and_then(|h| h.branch.clone());
        let recorded_base = header
            .and_then(|h| h.base.as_deref())
            .and_then(|b| CommitId::new(b).ok());
        let branch_tip = match &branch {
            Some(b) => repo.resolve(b)?,
            None => None,
        };
        // Runs saved before the base was recorded: where the branch split off the checkout.
        let base = match (recorded_base, &branch_tip) {
            (Some(base), _) => Some(base),
            (None, Some(tip)) => match repo.head()? {
                Some(head) => repo.merge_base(tip, &head)?,
                None => None,
            },
            (None, None) => repo.head()?,
        };
        let workdir = run.cwd.as_deref().map(PathBuf::from).filter(|d| d.is_dir());
        Ok(Self {
            branch,
            branch_tip,
            base,
            workdir,
        })
    }
}

/// The commit a run started from: recorded in its header, or for older runs where its
/// branch split off the checkout at `root`. Blocking: runs git.
pub fn run_base(root: &Path, run: &Run) -> Option<CommitId> {
    let repo = GitCli::open(root).ok()?;
    RunPlace::find(&repo, run).ok()?.base
}

/// Lines added and removed per file the run's agents changed, versus where the run
/// started; files without changes left out. Cheap while the worktree exists (two git
/// processes however many files), one process per file after. Blocking: runs git.
pub fn run_line_counts(root: &Path, run: &Run) -> crate::Result<Vec<(String, u32, u32)>> {
    let repo = GitCli::open(root)?;
    let place = RunPlace::find(&repo, run)?;
    let edited = run.files_edited();
    let count = |hunks: &[DiffHunk]| {
        hunks.iter().fold((0, 0), |(a, r), h| {
            (a + h.hunk.new_lines, r + h.hunk.old_lines)
        })
    };
    let mut out = Vec::new();
    if let Some(dir) = &place.workdir {
        let changes = GitCli::open(dir)?.working_tree_changes(place.base.as_ref())?;
        for (path, hunks) in changes {
            if edited.iter().any(|f| f == path.as_str()) {
                let (a, r) = count(&hunks);
                out.push((path.as_str().to_owned(), a, r));
            }
        }
    } else if let (Some(tip), Some(base)) = (&place.branch_tip, &place.base) {
        for file in &edited {
            let Ok(path) = RepoPath::new(file.clone()) else {
                continue;
            };
            let hunks = repo.diff_commits(base, tip, &path)?;
            if !hunks.is_empty() {
                let (a, r) = count(&hunks);
                out.push((file.clone(), a, r));
            }
        }
    }
    Ok(out)
}

/// A file as an agent run left it, with the run's changes to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFile {
    pub text: String,
    /// Versus the commit the run started from.
    pub hunks: Vec<DiffHunk>,
    /// Where the text came from, for a label: the worktree while it exists (live edits
    /// included), else the run's branch.
    pub from: RunFileSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunFileSource {
    Worktree,
    Branch(String),
}

/// Read `path` (relative to the run's directory) as the run left it. Prefers the run's
/// worktree, which also shows a live run's uncommitted edits; once that is removed, reads
/// the run's branch. Errors are messages for the reader. Blocking: runs git.
pub fn run_file(root: &Path, run: &Run, path: &RepoPath) -> Result<RunFile, String> {
    let fail = |e: crate::Error| format!("Couldn't read the run's {path}: {e}");
    let repo = GitCli::open(root).map_err(fail)?;
    let RunPlace {
        branch,
        branch_tip,
        base,
        workdir,
    } = RunPlace::find(&repo, run).map_err(fail)?;
    if let Some(dir) = workdir {
        let full = dir.join(path.as_str());
        let text = match std::fs::read(&full) {
            Ok(bytes) => {
                String::from_utf8(bytes).map_err(|_| format!("{path} isn't a text file."))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("The run deleted {path}."));
            }
            Err(e) => return Err(format!("Couldn't read {path}: {e}")),
        };
        let store = GitCli::open(dir).map_err(fail)?;
        let hunks = store.file_diff(base.as_ref(), path).map_err(fail)?;
        return Ok(RunFile {
            text,
            hunks,
            from: RunFileSource::Worktree,
        });
    }
    let (Some(branch), Some(tip)) = (branch.as_deref(), branch_tip) else {
        return Err(match branch {
            Some(b) => format!(
                "The run's worktree and its branch {b} are gone (merged or dropped), so its \
                 version of {path} can't be shown."
            ),
            None => {
                format!("The run's directory is gone, so its version of {path} can't be shown.")
            }
        });
    };
    let Some(blob) = repo.blob_at(&tip, path).map_err(fail)? else {
        return Err(format!("The run deleted {path}."));
    };
    let text = repo.blob_text(&blob).map_err(fail)?;
    let hunks = match &base {
        Some(base) => repo.diff_commits(base, &tip, path).map_err(fail)?,
        None => Vec::new(),
    };
    Ok(RunFile {
        text,
        hunks,
        from: RunFileSource::Branch(branch.to_owned()),
    })
}

/// The run saved most recently under `root`'s `.concede/runs/`, if any.
pub fn latest_run(root: &Path) -> Option<PathBuf> {
    let dir = root.join(crate::store::DATA_DIR).join("runs");
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()
        .map(|(_, path)| path)
}

/// Follows a saved run as it grows: each [`poll`](Self::poll) reads only what was added.
#[derive(Debug, Clone)]
pub struct RunTail {
    pub path: PathBuf,
    pub run: Run,
    /// Bytes read so far.
    offset: u64,
    /// The start of a line whose end hasn't been written yet, as bytes: a poll can land in
    /// the middle of a multi-byte character.
    partial: Vec<u8>,
    /// When the file last grew.
    pub last_growth: Option<std::time::SystemTime>,
}

impl RunTail {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_owned(),
            run: Run::new(),
            offset: 0,
            partial: Vec::new(),
            last_growth: None,
        }
    }

    /// Read what was added since the last poll. True when the run changed.
    pub fn poll(&mut self) -> std::io::Result<bool> {
        use std::io::{Seek, SeekFrom};
        let mut file = std::fs::File::open(&self.path)?;
        let meta = file.metadata()?;
        let len = meta.len();
        if len < self.offset {
            // Rewritten from the start: read it again.
            *self = Self::new(&self.path);
        }
        if len == self.offset {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut added = Vec::new();
        // `by_ref` lends the file to `take` instead of giving it away.
        file.by_ref()
            .take(len - self.offset)
            .read_to_end(&mut added)?;
        self.offset = len;
        self.last_growth = meta.modified().ok();
        self.partial.extend_from_slice(&added);
        // Only whole lines are decoded; a `\n` byte never occurs inside a UTF-8 character.
        if let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') {
            let rest = self.partial.split_off(end + 1);
            let complete = std::mem::replace(&mut self.partial, rest);
            for line in String::from_utf8_lossy(&complete).lines() {
                self.run.apply_line(line);
            }
        }
        Ok(true)
    }
}

/// Whether an untracked file is part of Concede's decision log (decisions, captures,
/// reviews), which a run commits with the code even though no agent wrote it with a file
/// tool: the MCP server and the capture hook write these.
pub fn is_decision_log_file(path: &RepoPath) -> bool {
    path.as_str().strip_prefix(".concede/").is_some_and(|rest| {
        rest.ends_with(".json") && !rest.starts_with("runs/") && !rest.starts_with("worktrees/")
    })
}

/// The `CLAUDE.md` files Claude Code would load twice for a run in `workdir`, a worktree
/// inside the repo at `root`: Claude Code also reads memory files in parent folders, and the
/// repo's own tracked ones are already in the worktree. `CLAUDE.local.md` is kept: it isn't
/// tracked, so the worktree doesn't have it. Empty when the run is in the repo itself.
pub fn duplicate_memory(root: &Path, workdir: &Path) -> Vec<PathBuf> {
    if workdir == root || !workdir.starts_with(root) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for dir in workdir.ancestors().skip(1) {
        if !dir.starts_with(root) {
            break;
        }
        for file in [dir.join("CLAUDE.md"), dir.join(".claude").join("CLAUDE.md")] {
            if file.is_file() {
                found.push(file);
            }
        }
    }
    found
}
