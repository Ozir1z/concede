//! [`ChangeStore`] implemented by running the `git` binary (ADR 0006).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

use crate::change_store::{
    BranchBase, ChangeStore, DiffHunk, parse_diff_hunks, parse_file_hunks, parse_hunk_headers,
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
        let out = self.git([
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            old.as_str(),
            new.as_str(),
        ])?;
        Ok(parse_hunk_headers(&out))
    }

    /// The default branch is the first that exists of `origin/HEAD`'s target, `origin/main`,
    /// `origin/master`, `main`, `master`. A remote-tracking ref comes first because the local
    /// `main` is often stale; on a local `main` with unpushed commits the base is
    /// `origin/main`, so those commits count as the branch's work.
    fn branch_base(&self) -> Result<Option<BranchBase>> {
        let Some(head) = self.head()? else {
            return Ok(None);
        };
        let branch = self
            .git_ok(["symbolic-ref", "--quiet", "--short", "HEAD"])?
            .filter(|b| !b.is_empty());
        let mut candidates: Vec<String> = Vec::new();
        if let Some(target) = self.git_ok([
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ])? {
            candidates.push(target);
        }
        candidates.extend(["origin/main", "origin/master", "main", "master"].map(String::from));
        for name in candidates {
            let spec = format!("{name}^{{commit}}");
            if self
                .git_ok(["rev-parse", "--verify", "--quiet", spec.as_str()])?
                .is_none()
            {
                continue;
            }
            // No merge-base means unrelated histories: there is no branch to speak of.
            let Some(base) = self.git_ok(["merge-base", "HEAD", name.as_str()])? else {
                return Ok(None);
            };
            let commit: CommitId = parse_object_id(&base)?;
            // HEAD is the default branch's tip or behind it: nothing of its own.
            if commit == head {
                return Ok(None);
            }
            return Ok(Some(BranchBase {
                branch,
                base_name: name,
                commit,
            }));
        }
        Ok(None)
    }

    /// One `git diff -U0` for the file. An untracked file (or one missing from `base`)
    /// doesn't show in `git diff`, so it is read directly and reported as wholly added.
    fn file_diff(&self, base: Option<&CommitId>, path: &RepoPath) -> Result<Vec<DiffHunk>> {
        let hunks = match base {
            Some(commit) => parse_diff_hunks(&self.git([
                "diff",
                "-U0",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                commit.as_str(),
                "--",
                path.as_str(),
            ])?),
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
        let Ok(content) = std::fs::read_to_string(self.root.join(path.as_str())) else {
            return Ok(hunks);
        };
        let lines = content.lines().count() as u32;
        Ok(if lines == 0 {
            Vec::new()
        } else {
            vec![DiffHunk {
                hunk: Hunk {
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: lines,
                },
                removed: Vec::new(),
            }]
        })
    }

    /// The whole working tree versus `base` in one `git diff`, plus untracked files read
    /// directly — one or two processes total, instead of four or five per file. This is the
    /// hot path when the app opens a repository (ADR 0021), so it must not scale with the
    /// file count.
    fn working_tree_changes(&self, base: Option<&CommitId>) -> Result<Vec<(RepoPath, Vec<Hunk>)>> {
        let Some(commit) = base else {
            // No commits yet (rare): the single-diff trick needs a base, so fall back to the
            // straightforward per-file path.
            let mut changes = Vec::new();
            for path in self.files()? {
                let hunks = self.changed_hunks(None, &path)?;
                if !hunks.is_empty() {
                    changes.push((path, hunks));
                }
            }
            return Ok(changes);
        };
        // Tracked changes (staged and unstaged) against HEAD, all in one call.
        let out = self.git([
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            commit.as_str(),
        ])?;
        let mut by_path: BTreeMap<RepoPath, Vec<Hunk>> = BTreeMap::new();
        for (path, hunks) in parse_file_hunks(&out) {
            if let Ok(path) = RepoPath::new(path) {
                by_path.entry(path).or_default().extend(hunks);
            }
        }
        // Untracked files aren't in `git diff`: mark each wholly added, counting lines with a
        // plain read (no git spawn, no blob written to the object store).
        for path in self.untracked_files()? {
            let Ok(content) = std::fs::read_to_string(self.root.join(path.as_str())) else {
                continue; // binary or unreadable: nothing to attribute to the map
            };
            let lines = content.lines().count() as u32;
            if lines > 0 {
                by_path.entry(path).or_default().push(Hunk {
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: lines,
                });
            }
        }
        Ok(by_path.into_iter().collect())
    }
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

fn run_git<I, S>(dir: &Path, args: I, stdin: Option<&[u8]>) -> Result<Output>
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
        .args([
            "--no-pager",
            "-c",
            "core.quotepath=off",
            "-c",
            "color.ui=never",
        ])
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
    let mut child = command.spawn().map_err(spawn_error)?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(input).map_err(spawn_error)?;
        // Dropping the pipe closes it, so git sees end of input.
    }
    child.wait_with_output().map_err(spawn_error)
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
            let r = h.new_side();
            r.start <= 4 && r.end >= 4
        }));
        // The untouched file is absent.
        assert!(find("src/B.cs").is_none());
        // The untracked file is wholly added.
        let new_hunks = find("src/New.cs").expect("New.cs is untracked");
        assert_eq!(new_hunks[0].new_side(), LineRange::new(1, 3).unwrap());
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
}
