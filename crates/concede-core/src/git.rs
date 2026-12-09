//! [`ChangeStore`] implemented by running the `git` binary (ADR 0006).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use crate::change_store::{
    BranchBase, BranchDiff, ChangeStore, DiffHunk, FileDiffs, WorktreeCleanup, parse_diff_hunks,
    parse_file_diffs, parse_hunk_headers,
};
use crate::error::{Error, Result};
use crate::model::{BlobId, CommitId, Hunk, RepoPath};

/// A git repository, accessed through the `git` command-line tool.
#[derive(Debug)]
pub struct GitCli {
    root: PathBuf,
    /// The empty blob's id (differs between SHA-1 and SHA-256 repositories).
    empty_blob: OnceLock<BlobId>,
}

impl GitCli {
    /// Open the repository containing `start` (any directory inside the work tree).
    pub fn discover(start: impl AsRef<Path>) -> Result<Self> {
        let start = start.as_ref();
        let output = run_git(start, ["rev-parse", "--show-toplevel"], None)?;
        if !output.status.success() {
            return Err(Error::NotARepository {
                path: start.to_path_buf(),
            });
        }
        // Keep git's own spelling of the root for running commands. Canonicalising here
        // would give `\\?\C:\...` paths on Windows, which git doesn't accept everywhere;
        // callers canonicalise when they compare paths instead.
        let root = PathBuf::from(stdout_line(&output));
        Ok(Self {
            root,
            empty_blob: OnceLock::new(),
        })
    }

    /// Open the repository at `dir`. When `dir` has a `.git` (a folder, or a file in a linked
    /// worktree) it is the root already and git isn't asked; otherwise as [`Self::discover`].
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref();
        if !dir.join(".git").exists() {
            return Self::discover(dir);
        }
        Ok(Self {
            root: dir.to_path_buf(),
            empty_blob: OnceLock::new(),
        })
    }

    /// Run git in the repository root and return stdout, failing on a non-zero exit.
    fn git<I, S>(&self, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S> + Clone,
        S: AsRef<OsStr>,
    {
        let output = run_git(&self.root, args.clone(), None)?;
        check(&output, args)?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Run git and report only whether it exited successfully (for `--verify`-style
    /// queries where failure means "no", not "error").
    fn git_ok<I, S>(&self, args: I) -> Result<Option<String>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let output = run_git(&self.root, args, None)?;
        Ok(output
            .status
            .success()
            .then(|| stdout_line(&output).to_owned()))
    }

    /// Untracked files not excluded by `.gitignore` (new files not yet added), sorted.
    /// These don't appear in `git diff`, so the change set adds them separately.
    fn untracked_files(&self) -> Result<Vec<RepoPath>> {
        let out = self.git(["ls-files", "-z", "--others", "--exclude-standard"])?;
        let mut files: Vec<RepoPath> = out
            .split('\0')
            .filter(|p| !p.is_empty())
            .filter(|p| self.root.join(p).is_file())
            .filter_map(|p| RepoPath::new(p).ok())
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// HEAD, the current branch and the default branch.
    fn refs(&self) -> Result<Refs> {
        let out = self.git([
            "for-each-ref",
            "--format=%(HEAD)%00%(refname)%00%(objectname)%00%(symref)",
            "refs/heads",
            "refs/remotes/origin",
        ])?;
        let (mut head, mut branch, mut origin_head) = (None, None, None);
        let mut tips: BTreeMap<&str, &str> = BTreeMap::new();
        for line in out.lines() {
            let mut fields = line.split('\0');
            let (Some(mark), Some(name), Some(id), Some(target)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if let (true, Some(short)) = (mark == "*", name.strip_prefix("refs/heads/")) {
                head = Some(parse_object_id::<CommitId>(id)?);
                branch = Some(short.to_owned());
            }
            if name == "refs/remotes/origin/HEAD" {
                origin_head = target.strip_prefix("refs/remotes/");
            }
            tips.insert(name, id);
        }
        if head.is_none() {
            head = self.head()?; // detached, or no commits yet
        }
        let candidates = origin_head
            .into_iter()
            .chain(["origin/main", "origin/master"])
            .map(|short| (short, format!("refs/remotes/{short}")))
            .chain(["main", "master"].map(|short| (short, format!("refs/heads/{short}"))));
        let mut default = None;
        for (short, full) in candidates {
            if let Some(id) = tips.get(full.as_str()) {
                default = Some((short.to_owned(), parse_object_id(id)?));
                break;
            }
        }
        Ok(Refs {
            head,
            branch,
            default,
        })
    }

    /// Where HEAD split off the default branch; see [`ChangeStore::branch_base`].
    fn base_of(&self, refs: &Refs) -> Result<Option<BranchBase>> {
        let (Some(head), Some((name, tip))) = (&refs.head, &refs.default) else {
            return Ok(None);
        };
        if head == tip {
            return Ok(None);
        }
        // No merge-base means unrelated histories: there is no branch to speak of.
        let Some(base) = self.git_ok(["merge-base", head.as_str(), tip.as_str()])? else {
            return Ok(None);
        };
        let commit: CommitId = parse_object_id(&base)?;
        // HEAD is behind the default branch: nothing of its own.
        if commit == *head {
            return Ok(None);
        }
        Ok(Some(BranchBase {
            branch: refs.branch.clone(),
            base_name: name.clone(),
            commit,
        }))
    }

    /// Tracked files' changes (staged and unstaged) versus a commit (or the merge-base with
    /// one, after `--merge-base`), in one call.
    fn diff_tracked(&self, against: &[&str]) -> Result<FileDiffs> {
        let mut args = DIFF.to_vec();
        args.extend(against);
        args.push("--");
        let out = self.git(args)?;
        Ok(parse_file_diffs(&out)
            .into_iter()
            .filter_map(|(path, hunks)| Some((RepoPath::new(path).ok()?, hunks)))
            .collect())
    }

    /// Files as wholly added, counting lines with a plain read. Binary or unreadable files
    /// are left out: they have no lines to attribute.
    fn whole_files(&self, paths: Vec<RepoPath>) -> FileDiffs {
        paths
            .into_iter()
            .filter_map(|path| {
                let hunk = whole_file(&self.root.join(path.as_str()))?;
                Some((path, vec![hunk]))
            })
            .collect()
    }

    fn empty_blob(&self) -> Result<BlobId> {
        if let Some(blob) = self.empty_blob.get() {
            return Ok(blob.clone());
        }
        let args = ["hash-object", "-w", "--stdin"];
        let output = run_git(&self.root, args, Some(b""))?;
        check(&output, args)?;
        let blob = parse_object_id::<BlobId>(stdout_line(&output))?;
        Ok(self.empty_blob.get_or_init(|| blob).clone())
    }
}

impl ChangeStore for GitCli {
    fn root(&self) -> &Path {
        &self.root
    }

    fn has_uncommitted_changes(&self) -> Result<bool> {
        let status = self.git(["status", "--porcelain", "--untracked-files=no"])?;
        Ok(!status.trim().is_empty())
    }

    fn untracked(&self) -> Result<Vec<RepoPath>> {
        self.untracked_files()
    }

    fn ignored(&self, paths: &[RepoPath]) -> Result<Vec<RepoPath>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        // -z applies to both stdin and stdout: NUL-separated, unquoted paths.
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_str().as_bytes());
            input.push(0);
        }
        let args = ["check-ignore", "-z", "--stdin"];
        // Not with --literal-pathspecs: check-ignore refuses any pathspec magic, and it
        // reads its paths from stdin as plain paths anyway.
        let output = run_git_with(&self.root, args, Some(&input), false)?;
        // Exit 1 means "none of them is ignored", not an error.
        if output.status.code() == Some(1) {
            return Ok(Vec::new());
        }
        check(&output, args)?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|p| !p.is_empty())
            .filter_map(|p| RepoPath::new(p).ok())
            .collect())
    }

    fn remove_empty_worktree(
        &self,
        path: &Path,
        branch: &str,
        base: &CommitId,
    ) -> Result<WorktreeCleanup> {
        if path.exists() {
            let status =
                GitCli::open(path)?.git(["status", "--porcelain", "--untracked-files=all"])?;
            if !status.trim().is_empty() {
                return Ok(WorktreeCleanup::HasChanges);
            }
        }
        if self.resolve(&format!("refs/heads/{branch}"))?.as_ref() != Some(base) {
            return Ok(WorktreeCleanup::HasCommits);
        }
        if path.exists() {
            // No --force: git itself refuses again if anything appeared since the check.
            self.git([
                OsStr::new("worktree"),
                OsStr::new("remove"),
                path.as_os_str(),
            ])?;
        } else {
            self.git(["worktree", "prune"])?; // the folder was deleted by hand
        }
        // -D, not -d: `-d` asks whether the branch is merged into *this* checkout's HEAD,
        // which may have moved on. The branch was just checked to point at `base`.
        self.git(["branch", "-D", "--quiet", branch])?;
        Ok(WorktreeCleanup::Removed)
    }

    fn commit_changes(&self, message: &str, new_files: &[RepoPath]) -> Result<Option<CommitId>> {
        self.git(["add", "-u"])?;
        let existing: Vec<&str> = new_files
            .iter()
            .map(RepoPath::as_str)
            .filter(|p| self.root.join(p).exists())
            .collect();
        if !existing.is_empty() {
            let mut args = vec!["add", "--"];
            args.extend(existing);
            self.git(args)?;
        }
        if self.git_ok(["diff", "--cached", "--quiet"])?.is_some() {
            return Ok(None); // exit 0: nothing staged
        }
        // A machine without a git identity still gets the run committed, as Concede.
        let has_identity = self.git_ok(["config", "user.email"])?.is_some();
        if has_identity {
            self.git(["commit", "-q", "-m", message])?;
        } else {
            self.git([
                "-c",
                "user.name=Concede",
                "-c",
                "user.email=concede@localhost",
                "commit",
                "-q",
                "-m",
                message,
            ])?;
        }
        self.head()
    }

    fn add_worktree(&self, path: &Path, branch: &str) -> Result<()> {
        let path = path.as_os_str();
        self.git([
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("--quiet"),
            OsStr::new("-b"),
            OsStr::new(branch),
            path,
        ])?;
        Ok(())
    }

    fn head(&self) -> Result<Option<CommitId>> {
        self.git_ok(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?
            .map(|id| parse_object_id(&id))
            .transpose()
    }

    fn commit_exists(&self, id: &CommitId) -> Result<bool> {
        let spec = format!("{id}^{{commit}}");
        Ok(self.git_ok(["cat-file", "-e", spec.as_str()])?.is_some())
    }

    fn user_name(&self) -> Result<Option<String>> {
        Ok(self
            .git_ok(["config", "user.name"])?
            .filter(|name| !name.trim().is_empty()))
    }

    fn files(&self) -> Result<Vec<RepoPath>> {
        // -z: NUL-separated, unquoted paths. A tracked file deleted from the work tree is
        // still listed by --cached, so keep only paths that exist on disk.
        let out = self.git([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--deduplicate",
        ])?;
        let mut files: Vec<RepoPath> = out
            .split('\0')
            .filter(|p| !p.is_empty())
            .filter(|p| self.root.join(p).is_file())
            .filter_map(|p| RepoPath::new(p).ok())
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    }

    fn snapshot(&self, path: &RepoPath) -> Result<Option<BlobId>> {
        if !self.root.join(path.as_str()).is_file() {
            return Ok(None);
        }
        // hash-object applies the same filters (line endings, attributes) git uses when
        // staging, so the blob matches what a commit would contain.
        let out = self.git(["hash-object", "-w", "--", path.as_str()])?;
        parse_object_id(out.trim()).map(Some)
    }

    fn blob_at(&self, commit: &CommitId, path: &RepoPath) -> Result<Option<BlobId>> {
        let spec = format!("{commit}:{path}");
        let Some(id) = self.git_ok(["rev-parse", "--verify", "--quiet", spec.as_str()])? else {
            return Ok(None);
        };
        // A path that names a directory resolves to a tree; that isn't a file blob.
        let kind = self.git(["cat-file", "-t", id.as_str()])?;
        if kind.trim() == "blob" {
            parse_object_id(&id).map(Some)
        } else {
            Ok(None)
        }
    }

    fn blob_exists(&self, blob: &BlobId) -> Result<bool> {
        let spec = format!("{blob}^{{blob}}");
        Ok(self.git_ok(["cat-file", "-e", spec.as_str()])?.is_some())
    }

    fn diff_blobs(&self, old: Option<&BlobId>, new: Option<&BlobId>) -> Result<Vec<Hunk>> {
        if old == new {
            return Ok(Vec::new());
        }
        let empty = self.empty_blob()?;
        let old = old.unwrap_or(&empty);
        let new = new.unwrap_or(&empty);
        let out = self.git(diff_args([old.as_str(), new.as_str()]))?;
        Ok(parse_hunk_headers(&out))
    }

    /// The default branch is the first that exists of `origin/HEAD`'s target, `origin/main`,
    /// `origin/master`, `main`, `master`. A remote-tracking ref comes first because the local
    /// `main` is often stale; on a local `main` with unpushed commits the base is
    /// `origin/main`, so those commits count as the branch's work.
    fn branch_base(&self) -> Result<Option<BranchBase>> {
        self.base_of(&self.refs()?)
    }

    fn resolve(&self, rev: &str) -> Result<Option<CommitId>> {
        let spec = format!("{rev}^{{commit}}");
        self.git_ok([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            spec.as_str(),
        ])?
        .map(|id| parse_object_id(&id))
        .transpose()
    }

    fn merge_base(&self, a: &CommitId, b: &CommitId) -> Result<Option<CommitId>> {
        self.git_ok(["merge-base", a.as_str(), b.as_str()])?
            .map(|id| parse_object_id(&id))
            .transpose()
    }

    fn blob_text(&self, blob: &BlobId) -> Result<String> {
        self.git(["cat-file", "blob", blob.as_str()])
    }

    fn diff_commits(
        &self,
        old: &CommitId,
        new: &CommitId,
        path: &RepoPath,
    ) -> Result<Vec<DiffHunk>> {
        // Between commits git reports added and deleted files too: no special cases.
        Ok(parse_diff_hunks(&self.git(diff_args([
            old.as_str(),
            new.as_str(),
            "--",
            path.as_str(),
        ]))?))
    }

    /// One `git diff -U0` for the file. An untracked file (or one missing from `base`)
    /// doesn't show in `git diff`, so it is read directly and reported as wholly added.
    fn file_diff(&self, base: Option<&CommitId>, path: &RepoPath) -> Result<Vec<DiffHunk>> {
        let hunks = match base {
            Some(commit) => {
                parse_diff_hunks(&self.git(diff_args([commit.as_str(), "--", path.as_str()]))?)
            }
            None => Vec::new(),
        };
        if !hunks.is_empty() {
            return Ok(hunks);
        }
        let in_base = match base {
            Some(commit) => self.blob_at(commit, path)?.is_some(),
            None => false,
        };
        if in_base {
            return Ok(hunks); // unchanged
        }
        Ok(whole_file(&self.root.join(path.as_str()))
            .into_iter()
            .collect())
    }

    /// The whole working tree versus `base` in one `git diff`, plus untracked files read
    /// directly: two processes total, however many files there are.
    fn working_tree_changes(&self, base: Option<&CommitId>) -> Result<FileDiffs> {
        let Some(commit) = base else {
            // No commits yet (rare): every file is new.
            return Ok(self.whole_files(self.files()?));
        };
        let tracked = self.diff_tracked(&[commit.as_str()])?;
        Ok(merge_diffs(
            tracked,
            &self.whole_files(self.untracked_files()?),
        ))
    }

    /// Five processes, where asking part by part took eleven: refs first, then everything
    /// else at once. Starting them early matters as much as their number. On Windows a
    /// process started while the app reads every source file was measured to stall for
    /// seconds, so nothing here waits for a call that could have been made sooner.
    fn branch_diff(&self) -> Result<BranchDiff> {
        let refs = self.refs()?;
        let Some(head) = refs.head.clone() else {
            let uncommitted = self.working_tree_changes(None)?;
            return Ok(BranchDiff {
                head: None,
                base: None,
                changes: uncommitted.clone(),
                uncommitted,
            });
        };
        let tip = match &refs.default {
            Some((_, tip)) if *tip != head => Some(tip.as_str()),
            _ => None,
        };
        // Scoped threads may borrow `self`; they are all joined before the scope ends.
        let (tracked, untracked, base, since_base) = std::thread::scope(|scope| {
            let tracked = scope.spawn(|| self.diff_tracked(&[head.as_str()]));
            let untracked = scope.spawn(|| Ok(self.whole_files(self.untracked_files()?)));
            let since_base =
                tip.map(|tip| scope.spawn(move || self.diff_tracked(&["--merge-base", tip])));
            let base = self.base_of(&refs);
            (join(tracked), join(untracked), base, since_base.map(join))
        });
        let untracked: Result<FileDiffs> = untracked;
        let untracked = untracked?;
        let uncommitted = merge_diffs(tracked?, &untracked);
        let base = base?;
        let changes = match &base {
            Some(base) => {
                // `--merge-base` needs git 2.30 and a single merge-base; otherwise diff
                // against the one we found.
                let tracked = match since_base {
                    Some(Ok(files)) => files,
                    _ => self.diff_tracked(&[base.commit.as_str()])?,
                };
                merge_diffs(tracked, &untracked)
            }
            None => uncommitted.clone(),
        };
        Ok(BranchDiff {
            head: Some(head),
            base,
            changes,
            uncommitted,
        })
    }
}

/// A file as one added hunk; `None` when it is empty, binary or unreadable.
fn whole_file(path: &Path) -> Option<DiffHunk> {
    let lines = std::fs::read_to_string(path).ok()?.lines().count() as u32;
    (lines > 0).then(|| DiffHunk {
        hunk: Hunk {
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: lines,
        },
        removed: Vec::new(),
    })
}

/// A scoped thread's result; a panic in it carries on in this thread.
fn join<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    handle
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// HEAD and the default branch, from one git call.
struct Refs {
    head: Option<CommitId>,
    /// The current branch, or `None` when HEAD is detached.
    branch: Option<String>,
    /// The default branch's short name and tip, if one was found.
    default: Option<(String, CommitId)>,
}

fn merge_diffs(tracked: FileDiffs, untracked: &FileDiffs) -> FileDiffs {
    let mut by_path: BTreeMap<RepoPath, Vec<DiffHunk>> = BTreeMap::new();
    for (path, hunks) in tracked.into_iter().chain(untracked.iter().cloned()) {
        by_path.entry(path).or_default().extend(hunks);
    }
    by_path.into_iter().collect()
}

/// How to start git: the executable, and the `PATH` it needs if not ours.
struct GitProgram {
    exe: PathBuf,
    path: Option<OsString>,
}

/// The git to run, looked up once per process. On Windows the `git.exe` on `PATH` is
/// usually Git for Windows' small wrapper, which starts the real one: two processes per
/// call, about 100 ms each with antivirus. So look through the wrapper where we can.
fn git_program() -> &'static GitProgram {
    static PROGRAM: OnceLock<GitProgram> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real = if cfg!(windows) { real_git(&path) } else { None };
        real.unwrap_or_else(|| GitProgram {
            exe: PathBuf::from("git"),
            path: None,
        })
    })
}

/// The real git behind Git for Windows' wrapper, if the first git on `path` is that
/// wrapper. The wrapper's other job is to put its own tools on `PATH` (filters such as
/// git-lfs run through its shell), so that is done here too.
fn real_git(path: &OsStr) -> Option<GitProgram> {
    let wrapper_dir = std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .find(|dir| dir.join("git.exe").is_file())?;
    let install = match wrapper_dir.file_name()?.to_str()? {
        "cmd" | "bin" => wrapper_dir.parent()?,
        _ => return None,
    };
    let tools = ["mingw64", "clangarm64", "mingw32"]
        .iter()
        .map(|arch| install.join(arch).join("bin"))
        .find(|bin| bin.join("git.exe").is_file())?;
    let dirs = [tools.clone(), install.join("usr").join("bin")]
        .into_iter()
        .chain(std::env::split_paths(path));
    Some(GitProgram {
        exe: tools.join("git.exe"),
        path: Some(std::env::join_paths(dirs).ok()?),
    })
}

/// Git processes asked for but not started yet. Process starts queue behind each other on
/// Windows (the standard library holds a lock), and reading many files at the same time
/// was measured to stall them for seconds, so bulk reads let the queue empty first.
struct Starts {
    pending: Mutex<usize>,
    changed: Condvar,
}

static STARTS: Starts = Starts {
    pending: Mutex::new(0),
    changed: Condvar::new(),
};

impl Starts {
    /// Counts a start as pending until the guard drops.
    fn begin(&self) -> StartGuard<'_> {
        *self.lock() += 1;
        StartGuard(self)
    }

    fn wait(&self, limit: Duration) {
        let pending = self.lock();
        // A timeout or a poisoned lock only means reading now: this is an optimisation.
        let _ = self
            .changed
            .wait_timeout_while(pending, limit, |pending| *pending > 0);
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct StartGuard<'a>(&'a Starts);

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        *self.0.lock() -= 1;
        self.0.changed.notify_all();
    }
}

/// Before reading many files: wait, briefly, until git processes already asked for have
/// started. Only Windows needs it.
pub(crate) fn let_git_start() {
    if cfg!(windows) {
        STARTS.wait(Duration::from_secs(1));
    }
}

/// How every diff is asked for: no context, no colour or external tools, and fixed
/// prefixes because the user's config can change or drop them. `--no-renames` makes a
/// rename a deletion plus an addition: a pure rename has no hunks, so it would otherwise
/// vanish from the change set.
const DIFF: [&str; 8] = [
    "diff",
    "-U0",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// [`DIFF`] followed by `rest`.
fn diff_args<'a>(rest: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    DIFF.iter().copied().chain(rest).collect()
}

fn run_git<I, S>(dir: &Path, args: I, stdin: Option<&[u8]>) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_git_with(dir, args, stdin, true)
}

/// [`run_git`], choosing whether paths in the arguments are literal (`literal_pathspecs`);
/// only a command that rejects pathspec magic outright (`check-ignore`) turns it off.
fn run_git_with<I, S>(
    dir: &Path,
    args: I,
    stdin: Option<&[u8]>,
    literal_pathspecs: bool,
) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let program = git_program();
    let mut command = Command::new(&program.exe);
    if let Some(path) = &program.path {
        command.env("PATH", path);
    }
    command
        .arg("-C")
        .arg(dir)
        // Stable, machine-readable output regardless of the user's config and locale.
        .arg("--no-pager")
        // A path is a path, never a pattern: `app/[id]/page.tsx` must not match
        // `app/i/page.tsx`.
        .args(literal_pathspecs.then_some("--literal-pathspecs"))
        .args(["-c", "core.quotepath=off", "-c", "color.ui=never"])
        .args(args)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let spawn_error = |source: std::io::Error| {
        if source.kind() == std::io::ErrorKind::NotFound {
            Error::GitNotFound
        } else {
            Error::Io {
                path: PathBuf::from("git"),
                source,
            }
        }
    };
    let starting = STARTS.begin();
    let mut child = command.spawn().map_err(spawn_error)?;
    drop(starting);
    let Some(input) = stdin else {
        return child.wait_with_output().map_err(spawn_error);
    };
    // Write stdin on its own thread while this one reads stdout: with a large input git
    // fills its stdout pipe and stops reading stdin, and writing everything first would
    // wait forever. A scoped thread may borrow `input`; the scope joins it before returning.
    let pipe = child.stdin.take();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || match pipe {
            // Dropping the pipe at the end closes it, so git sees end of input.
            Some(mut pipe) => pipe.write_all(input),
            None => Ok(()),
        });
        let output = child.wait_with_output().map_err(spawn_error)?;
        // A broken pipe means git stopped reading early (it exited); its status says why.
        match writer.join() {
            Ok(Err(e)) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(spawn_error(e)),
            _ => Ok(output),
        }
    })
}

fn check<I, S>(output: &Output, args: I) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if output.status.success() {
        return Ok(());
    }
    let command = args
        .into_iter()
        .map(|a| a.as_ref().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    Err(Error::Git {
        command: format!("git {command}"),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}

fn stdout_line(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout)
        .unwrap_or_default()
        .trim()
}

fn parse_object_id<T>(text: &str) -> Result<T>
where
    T: TryFrom<String, Error = crate::model::InvalidObjectId>,
{
    T::try_from(text.to_owned()).map_err(|e| Error::Git {
        command: "git (object id)".into(),
        stderr: e.to_string(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    /// A throwaway repository with deterministic config, independent of the user's.
    pub(crate) struct TestRepo {
        pub dir: tempfile::TempDir,
    }

    impl TestRepo {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let repo = Self { dir };
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.name", "Test User"]);
            repo.git(&["config", "user.email", "test@example.invalid"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            repo.git(&["config", "core.autocrlf", "false"]);
            repo
        }

        pub fn path(&self) -> &Path {
            self.dir.path()
        }

        pub fn git(&self, args: &[&str]) -> String {
            let output = run_git(self.path(), args, None).unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        pub fn write(&self, path: &str, content: &str) {
            let full = self.path().join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, content).unwrap();
        }

        pub fn commit_all(&self, message: &str) -> CommitId {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", message]);
            CommitId::new(self.git(&["rev-parse", "HEAD"])).unwrap()
        }

        pub fn store(&self) -> GitCli {
            GitCli::discover(self.path()).unwrap()
        }
    }

    /// `n` numbered lines: "line 1\nline 2\n...".
    pub(crate) fn lines(n: u32) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn p(path: &str) -> RepoPath {
        RepoPath::new(path).unwrap()
    }

    #[test]
    fn uncommitted_changes_ignore_untracked_files() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        repo.commit_all("base");
        let git = repo.store();
        assert!(!git.has_uncommitted_changes().unwrap());
        repo.write("new.txt", "n\n");
        assert!(!git.has_uncommitted_changes().unwrap());
        repo.write("a.txt", "changed\n");
        assert!(git.has_uncommitted_changes().unwrap());
    }

    #[test]
    fn commit_changes_takes_tracked_changes_and_named_new_files_only() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        let base = repo.commit_all("base");
        let git = repo.store();
        assert_eq!(git.commit_changes("nothing", &[]).unwrap(), None);
        repo.write("a.txt", "b\n");
        repo.write("new/b.txt", "n\n");
        repo.write("build/out.bin", "junk\n");
        let named = [p("new/b.txt"), p("gone.txt")];
        let commit = git
            .commit_changes("agent run", &named)
            .unwrap()
            .expect("commit");
        assert_ne!(commit, base);
        assert_eq!(repo.git(&["status", "--porcelain"]), "?? build/");
        assert_eq!(git.untracked().unwrap(), [p("build/out.bin")]);
        assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "agent run");
        assert!(repo.git(&["show", "--stat", "HEAD"]).contains("new/b.txt"));
    }

    #[test]
    fn a_finished_branch_can_be_read_without_its_worktree() {
        let repo = TestRepo::new();
        let git = repo.store();
        repo.write("a.txt", "one\ntwo\nthree\n");
        let base = repo.commit_all("base");
        repo.git(&["checkout", "-q", "-b", "concede/x"]);
        repo.write("a.txt", "one\n2\nthree\n");
        repo.write("new.txt", "fresh\n");
        let tip = repo.commit_all("run");
        repo.git(&["checkout", "-q", "-"]);
        assert_eq!(git.resolve("concede/x").unwrap(), Some(tip.clone()));
        assert_eq!(git.resolve("concede/gone").unwrap(), None);
        assert_eq!(
            git.resolve("--help").unwrap(),
            None,
            "never read as an option"
        );
        assert_eq!(git.merge_base(&tip, &base).unwrap(), Some(base.clone()));
        let blob = git.blob_at(&tip, &p("a.txt")).unwrap().expect("blob");
        assert_eq!(git.blob_text(&blob).unwrap(), "one\n2\nthree\n");
        let changed = git.diff_commits(&base, &tip, &p("a.txt")).unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].removed, ["two"]);
        let added = git.diff_commits(&base, &tip, &p("new.txt")).unwrap();
        assert_eq!(added.len(), 1, "a new file is one added hunk");
        assert!(
            git.diff_commits(&base, &tip, &p("none.txt"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn add_worktree_checks_out_head_on_a_new_branch() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        let base = repo.commit_all("base");
        let other = tempfile::tempdir().unwrap();
        let path = other.path().join("wt");
        repo.store().add_worktree(&path, "concede/try").unwrap();
        assert_eq!(fs::read_to_string(path.join("a.txt")).unwrap(), "a\n");
        assert!(repo.git(&["branch", "--list"]).contains("concede/try"));
        assert!(repo.store().add_worktree(&path, "concede/try").is_err());
        // Ignored files (build output) don't count as work.
        fs::write(repo.path().join(".git/info/exclude"), "bin/\n").unwrap();
        fs::create_dir_all(path.join("bin")).unwrap();
        fs::write(path.join("bin/out.dll"), "build output").unwrap();
        let cleanup = repo
            .store()
            .remove_empty_worktree(&path, "concede/try", &base);
        assert_eq!(cleanup.unwrap(), WorktreeCleanup::Removed);
        assert!(!path.exists());
        assert!(!repo.git(&["branch", "--list"]).contains("concede/try"));
    }

    #[test]
    fn a_worktree_with_work_in_it_is_never_removed() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        let base = repo.commit_all("base");
        let other = tempfile::tempdir().unwrap();
        let path = other.path().join("wt");
        let git = repo.store();
        git.add_worktree(&path, "concede/try").unwrap();

        // A file made by a shell command: untracked, never staged by an edit tool.
        fs::write(path.join("made-by-bash.cs"), "x\n").unwrap();
        let cleanup = git.remove_empty_worktree(&path, "concede/try", &base);
        assert_eq!(cleanup.unwrap(), WorktreeCleanup::HasChanges);
        assert!(path.join("made-by-bash.cs").exists());

        // The agent committed it itself.
        run_git(&path, ["add", "-A"], None).unwrap();
        run_git(&path, ["commit", "-q", "-m", "agent"], None).unwrap();
        let cleanup = git.remove_empty_worktree(&path, "concede/try", &base);
        assert_eq!(cleanup.unwrap(), WorktreeCleanup::HasCommits);
        assert!(path.exists());
        assert!(git.resolve("concede/try").unwrap().is_some());

        // Worktree folder deleted by hand: the branch's commits still stay.
        fs::remove_dir_all(&path).unwrap();
        let cleanup = git.remove_empty_worktree(&path, "concede/try", &base);
        assert_eq!(cleanup.unwrap(), WorktreeCleanup::HasCommits);
        assert!(git.resolve("concede/try").unwrap().is_some());
    }

    #[test]
    fn discover_finds_the_root_from_a_subdirectory() {
        let repo = TestRepo::new();
        repo.write("src/deep/a.txt", "x\n");
        let git = GitCli::discover(repo.path().join("src/deep")).unwrap();
        assert_eq!(
            git.root().canonicalize().unwrap(),
            repo.path().canonicalize().unwrap()
        );
    }

    #[test]
    fn open_works_at_the_root_and_below_it() {
        let repo = TestRepo::new();
        repo.write("src/A.cs", "a\n");
        let commit = repo.commit_all("base");
        for dir in [repo.path().to_path_buf(), repo.path().join("src")] {
            let git = GitCli::open(&dir).unwrap();
            assert!(git.root().join("src/A.cs").is_file());
            assert_eq!(git.head().unwrap(), Some(commit.clone()));
        }
    }

    #[test]
    fn waiting_for_starts_ends_when_they_have_started_or_time_is_up() {
        let starts = Starts {
            pending: Mutex::new(0),
            changed: Condvar::new(),
        };
        starts.wait(Duration::from_secs(60)); // nothing pending: returns at once
        let guard = starts.begin();
        starts.wait(Duration::from_millis(1)); // still pending: gives up
        std::thread::scope(|scope| {
            scope.spawn(|| starts.wait(Duration::from_secs(60)));
            drop(guard); // releases the waiter
        });
        assert_eq!(*starts.lock(), 0);
    }

    #[test]
    fn looks_through_the_windows_wrapper_only_where_the_real_git_exists() {
        let dir = tempfile::tempdir().unwrap();
        let file = |parts: &str| {
            let full = dir.path().join(parts);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, "").unwrap();
        };
        file("Git/cmd/git.exe");
        let cmd = dir.path().join("Git/cmd");
        let path = std::env::join_paths([&cmd]).unwrap();
        assert!(real_git(&path).is_none(), "no real git beside the wrapper");

        file("Git/mingw64/bin/git.exe");
        let found = real_git(&path).unwrap();
        let tools = dir.path().join("Git").join("mingw64").join("bin");
        assert_eq!(found.exe, tools.join("git.exe"));
        let dirs: Vec<_> = std::env::split_paths(&found.path.unwrap()).collect();
        assert_eq!(dirs[0], tools);
        assert_eq!(dirs.last(), Some(&cmd), "the caller's PATH is kept");

        // Some other git first on PATH wins, untouched.
        file("other/git.exe");
        let path = std::env::join_paths([&dir.path().join("other"), &cmd]).unwrap();
        assert!(real_git(&path).is_none());
    }

    #[test]
    fn discover_outside_a_repository_fails_clearly() {
        let dir = tempfile::tempdir().unwrap();
        // Guard against the temp dir itself living inside some repository.
        if run_git(dir.path(), ["rev-parse"], None)
            .unwrap()
            .status
            .success()
        {
            return;
        }
        assert!(matches!(
            GitCli::discover(dir.path()),
            Err(Error::NotARepository { .. })
        ));
    }

    #[test]
    fn head_is_none_before_the_first_commit() {
        let repo = TestRepo::new();
        let git = repo.store();
        assert_eq!(git.head().unwrap(), None);
        repo.write("a.txt", "x\n");
        let commit = repo.commit_all("first");
        assert_eq!(git.head().unwrap(), Some(commit.clone()));
        assert!(git.commit_exists(&commit).unwrap());
        assert!(
            !git.commit_exists(&CommitId::new("0".repeat(40)).unwrap())
                .unwrap()
        );
    }

    #[test]
    fn working_tree_changes_covers_tracked_edits_and_untracked_files() {
        use crate::model::LineRange;
        let repo = TestRepo::new();
        repo.write("src/A.cs", &lines(10));
        repo.write("src/B.cs", &lines(10));
        let base = repo.commit_all("base");
        let git = repo.store();

        // A clean tree reports nothing.
        assert!(git.working_tree_changes(Some(&base)).unwrap().is_empty());

        // Edit a tracked file (line 4) and add a new untracked file.
        let mut a: Vec<String> = lines(10).lines().map(str::to_owned).collect();
        a[3] = "changed".into();
        repo.write("src/A.cs", &(a.join("\n") + "\n"));
        repo.write("src/New.cs", &lines(3));

        let changes = git.working_tree_changes(Some(&base)).unwrap();
        let find = |name: &str| {
            changes
                .iter()
                .find(|(path, _)| path.as_str() == name)
                .map(|(_, hunks)| hunks.clone())
        };

        let a_hunks = find("src/A.cs").expect("A.cs changed");
        assert!(a_hunks.iter().any(|h| {
            let r = h.hunk.new_side();
            r.start <= 4 && r.end >= 4
        }));
        // The untouched file is absent.
        assert!(find("src/B.cs").is_none());
        // The untracked file is wholly added.
        let new_hunks = find("src/New.cs").expect("New.cs is untracked");
        assert_eq!(new_hunks[0].hunk.new_side(), LineRange::new(1, 3).unwrap());
    }

    #[test]
    fn branch_base_is_the_merge_base_with_the_default_branch() {
        let repo = TestRepo::new();
        let git = repo.store();
        assert_eq!(git.branch_base().unwrap(), None, "no commits yet");
        repo.write("a.txt", &lines(5));
        let base = repo.commit_all("base");
        // On main itself there is no branch of its own.
        assert_eq!(git.branch_base().unwrap(), None);

        repo.git(&["checkout", "-q", "-b", "feature/x"]);
        repo.write("a.txt", &lines(6));
        repo.commit_all("feature work");
        // main moves on after the branch split off; the base stays at the split.
        repo.git(&["checkout", "-q", "main"]);
        repo.write("b.txt", "x\n");
        repo.commit_all("main moves on");
        repo.git(&["checkout", "-q", "feature/x"]);

        let found = git
            .branch_base()
            .unwrap()
            .expect("feature branch has a base");
        assert_eq!(found.commit, base);
        assert_eq!(found.base_name, "main");
        assert_eq!(found.branch.as_deref(), Some("feature/x"));
    }

    #[test]
    fn branch_changes_include_commits_and_uncommitted_edits() {
        let repo = TestRepo::new();
        repo.write("src/A.cs", &lines(10));
        repo.write("src/B.cs", &lines(10));
        repo.commit_all("base");
        repo.git(&["checkout", "-q", "-b", "feature"]);
        // Committed on the branch: A line 3. Uncommitted: B line 7, and a new file.
        repo.write("src/A.cs", &lines(10).replace("line 3\n", "changed\n"));
        repo.commit_all("branch commit");
        repo.write("src/B.cs", &lines(10).replace("line 7\n", "edited\n"));
        repo.write("src/C.cs", "new\n");
        let git = repo.store();
        let base = git.branch_base().unwrap().unwrap();
        let files: Vec<String> = git
            .working_tree_changes(Some(&base.commit))
            .unwrap()
            .into_iter()
            .map(|(p, _)| p.to_string())
            .collect();
        assert_eq!(files, vec!["src/A.cs", "src/B.cs", "src/C.cs"]);
    }

    #[test]
    fn branch_diff_agrees_with_asking_part_by_part() {
        let repo = TestRepo::new();
        let git = repo.store();
        let parts = |git: &GitCli| {
            let head = git.head().unwrap();
            let base = git.branch_base().unwrap();
            let uncommitted = git.working_tree_changes(head.as_ref()).unwrap();
            let changes = match &base {
                Some(b) => git.working_tree_changes(Some(&b.commit)).unwrap(),
                None => uncommitted.clone(),
            };
            BranchDiff {
                head,
                base,
                changes,
                uncommitted,
            }
        };
        repo.write("src/My File.cs", &lines(4));
        let empty = git.branch_diff().unwrap();
        assert_eq!(empty, parts(&git), "no commits yet");
        assert_eq!(empty.changes.len(), 1);

        repo.write("src/A.cs", &lines(6));
        repo.commit_all("base");
        // Prefixes the user may have configured must not leak into paths.
        repo.git(&["config", "diff.mnemonicPrefix", "true"]);
        assert_eq!(git.branch_diff().unwrap(), parts(&git), "on main, clean");

        repo.git(&["checkout", "-q", "-b", "feature"]);
        repo.write("src/A.cs", &lines(6).replace("line 2\n", "two\n"));
        repo.commit_all("branch work");
        repo.write("src/My File.cs", &lines(4).replace("line 3\n", "three\n"));
        repo.write("src/New.cs", "new\n");
        let diff = git.branch_diff().unwrap();
        assert_eq!(diff, parts(&git));
        let names = |files: &FileDiffs| -> Vec<String> {
            files.iter().map(|(p, _)| p.to_string()).collect()
        };
        assert_eq!(
            names(&diff.changes),
            vec!["src/A.cs", "src/My File.cs", "src/New.cs"]
        );
        assert_eq!(
            names(&diff.uncommitted),
            vec!["src/My File.cs", "src/New.cs"]
        );

        // Detached: the same base, but no branch name.
        repo.git(&["checkout", "-q", "--detach"]);
        let detached = git.branch_diff().unwrap();
        assert_eq!(detached.base.as_ref().unwrap().branch, None);
        assert_eq!(detached.changes, diff.changes);
    }

    #[test]
    fn the_default_branch_follows_origin_head() {
        let repo = TestRepo::new();
        repo.write("a.txt", "one\n");
        let base = repo.commit_all("base");
        repo.git(&["update-ref", "refs/remotes/origin/develop", base.as_str()]);
        repo.git(&["update-ref", "refs/remotes/origin/main", base.as_str()]);
        repo.git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
        ]);
        repo.write("a.txt", "two\n");
        repo.commit_all("unpushed on main");
        let found = repo.store().branch_base().unwrap().unwrap();
        assert_eq!(found.base_name, "origin/develop");
        assert_eq!(found.branch.as_deref(), Some("main"));
    }

    #[test]
    fn file_diff_has_removed_text_and_treats_new_files_as_added() {
        let repo = TestRepo::new();
        repo.write("src/A.cs", &lines(6));
        let base = repo.commit_all("base");
        repo.write(
            "src/A.cs",
            "line 1\nline 2\nline three\nline 4\nline 6\nline 7\n",
        );
        repo.write("src/New.cs", "a\nb\n");
        let git = repo.store();

        let diff = git.file_diff(Some(&base), &p("src/A.cs")).unwrap();
        let removed: Vec<&str> = diff
            .iter()
            .flat_map(|h| h.removed.iter().map(String::as_str))
            .collect();
        assert_eq!(removed, vec!["line 3", "line 5"]);

        let added = git.file_diff(Some(&base), &p("src/New.cs")).unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!((added[0].hunk.new_start, added[0].hunk.new_lines), (1, 2));
        // An unchanged file has no diff.
        repo.commit_all("all in");
        let head = git.head().unwrap().unwrap();
        assert!(
            git.file_diff(Some(&head), &p("src/A.cs"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn user_name_comes_from_git_config() {
        assert_eq!(
            TestRepo::new().store().user_name().unwrap().as_deref(),
            Some("Test User")
        );
    }

    #[test]
    fn snapshot_blob_at_and_diff_agree() {
        let repo = TestRepo::new();
        repo.write("src/a.txt", &lines(10));
        let base = repo.commit_all("base");
        let git = repo.store();

        // Replace line 3, insert two lines after line 7, delete line 10.
        let mut content: Vec<String> = lines(10).lines().map(str::to_owned).collect();
        content[2] = "changed 3".into();
        content.insert(7, "new a".into());
        content.insert(8, "new b".into());
        content.pop();
        repo.write("src/a.txt", &(content.join("\n") + "\n"));

        let hunks = git.changed_hunks(Some(&base), &p("src/a.txt")).unwrap();
        assert_eq!(
            hunks,
            vec![
                Hunk {
                    old_start: 3,
                    old_lines: 1,
                    new_start: 3,
                    new_lines: 1
                },
                Hunk {
                    old_start: 7,
                    old_lines: 0,
                    new_start: 8,
                    new_lines: 2
                },
                Hunk {
                    old_start: 10,
                    old_lines: 1,
                    new_start: 11,
                    new_lines: 0
                },
            ]
        );

        let committed = git.blob_at(&base, &p("src/a.txt")).unwrap().unwrap();
        let current = git.snapshot(&p("src/a.txt")).unwrap().unwrap();
        assert_ne!(committed, current);
        assert!(git.blob_exists(&current).unwrap());
        assert_eq!(
            git.diff_blob_to_worktree(&current, &p("src/a.txt"))
                .unwrap(),
            vec![]
        );
        assert_eq!(
            git.diff_blobs(Some(&committed), Some(&current)).unwrap(),
            hunks
        );
    }

    #[test]
    fn new_and_deleted_files_diff_against_empty() {
        let repo = TestRepo::new();
        repo.write("keep.txt", "x\n");
        repo.write("gone.txt", &lines(3));
        let base = repo.commit_all("base");
        let git = repo.store();

        repo.write("new.txt", &lines(4));
        assert_eq!(
            git.changed_hunks(Some(&base), &p("new.txt")).unwrap(),
            vec![Hunk {
                old_start: 0,
                old_lines: 0,
                new_start: 1,
                new_lines: 4
            }]
        );
        // Also with no commits at all.
        assert_eq!(git.changed_hunks(None, &p("new.txt")).unwrap().len(), 1);

        fs::remove_file(repo.path().join("gone.txt")).unwrap();
        assert_eq!(git.snapshot(&p("gone.txt")).unwrap(), None);
        assert_eq!(
            git.changed_hunks(Some(&base), &p("gone.txt")).unwrap(),
            vec![Hunk {
                old_start: 1,
                old_lines: 3,
                new_start: 0,
                new_lines: 0
            }]
        );
    }

    #[test]
    fn blob_at_ignores_directories_and_missing_paths() {
        let repo = TestRepo::new();
        repo.write("src/a.txt", "x\n");
        let base = repo.commit_all("base");
        let git = repo.store();
        assert_eq!(git.blob_at(&base, &p("src")).unwrap(), None);
        assert_eq!(git.blob_at(&base, &p("missing.txt")).unwrap(), None);
        assert!(
            !git.blob_exists(&BlobId::new("1".repeat(40)).unwrap())
                .unwrap()
        );
    }

    #[test]
    fn files_lists_tracked_and_untracked_but_not_ignored_or_deleted() {
        let repo = TestRepo::new();
        repo.write(".gitignore", "bin/\n");
        repo.write("src/a.cs", "class A {}\n");
        repo.write("gone.cs", "x\n");
        repo.commit_all("init");
        fs::remove_file(repo.path().join("gone.cs")).unwrap();
        repo.write("src/new.cs", "class N {}\n");
        repo.write("bin/out.dll", "binary\n");

        let files = repo.store().files().unwrap();
        assert_eq!(files, vec![p(".gitignore"), p("src/a.cs"), p("src/new.cs")]);
    }

    #[test]
    fn paths_with_spaces_and_unicode_work() {
        let repo = TestRepo::new();
        repo.write("dir with space/ünïcode.txt", &lines(2));
        let git = repo.store();
        let path = p("dir with space/ünïcode.txt");
        assert!(git.snapshot(&path).unwrap().is_some());
        assert_eq!(git.changed_hunks(None, &path).unwrap().len(), 1);
    }

    #[test]
    fn a_pure_rename_shows_as_the_new_file() {
        let repo = TestRepo::new();
        repo.write("Orig.cs", &lines(3));
        let head = repo.commit_all("one");
        repo.git(&["mv", "Orig.cs", "Renamed.cs"]);
        let git = repo.store();
        let changes = git.working_tree_changes(Some(&head)).unwrap();
        let paths: Vec<&str> = changes.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ["Renamed.cs"]);
        assert_eq!(
            git.file_diff(Some(&head), &p("Renamed.cs")).unwrap().len(),
            1
        );
    }

    #[test]
    fn paths_are_literal_not_patterns() {
        let repo = TestRepo::new();
        repo.write("app/[id]/page.tsx", &lines(2));
        repo.write("app/i/page.tsx", &lines(2));
        let head = repo.commit_all("one");
        repo.write("app/i/page.tsx", "changed\n");
        let git = repo.store();
        // Only the other file changed: the bracketed one has no diff of its own.
        assert!(
            git.file_diff(Some(&head), &p("app/[id]/page.tsx"))
                .unwrap()
                .is_empty()
        );
        repo.write("app/[id]/new.tsx", "new\n");
        repo.write("app/i/new.tsx", "new\n");
        git.commit_changes("two", &[p("app/[id]/new.tsx")]).unwrap();
        assert!(!repo.git(&["ls-files", "app/i/new.tsx"]).contains("new.tsx"));
    }

    #[cfg(unix)] // Windows doesn't allow `"` in file names.
    #[test]
    fn quoted_paths_come_back_unquoted() {
        let repo = TestRepo::new();
        repo.write("we\"ird name.cs", &lines(2));
        let head = repo.commit_all("one");
        repo.write("we\"ird name.cs", "changed\n");
        let changes = repo.store().working_tree_changes(Some(&head)).unwrap();
        let paths: Vec<&str> = changes.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ["we\"ird name.cs"]);
    }
}
