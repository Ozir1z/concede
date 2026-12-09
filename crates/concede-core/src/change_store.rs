//! Version-control access behind one trait, so the engine can be swapped (ADR 0006).
//!
//! The required methods are small primitives; the higher-level operations named in the
//! ADR (`changed_hunks`, `diff_blob_to_worktree`) are provided on top of them, so a
//! second engine (Jujutsu, gix) only implements the primitives.

use std::borrow::Cow;
use std::path::Path;

use crate::error::Result;
use crate::model::{BlobId, CommitId, Hunk, RepoPath};

/// Where the current branch split off the repository's default branch (ADR 0022).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchBase {
    /// The current branch, or `None` when HEAD is detached.
    pub branch: Option<String>,
    /// The default branch compared against, as git names it (`origin/main`, `main`).
    pub base_name: String,
    /// The merge-base of HEAD and `base_name`: where the branch's own work starts.
    pub commit: CommitId,
}

/// One hunk of a file's diff, with the text of the lines it removed, so the diff can be
/// drawn inline (added lines are read from the current file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub hunk: Hunk,
    /// The removed lines' text, in order, without line endings.
    pub removed: Vec<String>,
}

/// Changed files with their hunks, sorted by path.
pub type FileDiffs = Vec<(RepoPath, Vec<DiffHunk>)>;

/// The working tree measured two ways at once (ADR 0022).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchDiff {
    pub head: Option<CommitId>,
    /// Where the branch split off, or `None` on the default branch.
    pub base: Option<BranchBase>,
    /// Versus `base`, or the same as `uncommitted` when there is none.
    pub changes: FileDiffs,
    /// Versus HEAD.
    pub uncommitted: FileDiffs,
}

/// What `concede-core` needs from a version-control system.
///
/// Methods are synchronous and may spawn processes or do I/O: call them from the CLI
/// directly, and from background tasks in the app, never on the UI thread.
pub trait ChangeStore {
    /// Repository root (the git toplevel).
    fn root(&self) -> &Path;

    /// Current HEAD commit, or `None` in a repository with no commits yet.
    fn head(&self) -> Result<Option<CommitId>>;

    /// Whether `id` names a commit in this repository.
    fn commit_exists(&self, id: &CommitId) -> Result<bool>;

    /// The configured user name, used as the default actor for reviews and links.
    fn user_name(&self) -> Result<Option<String>>;

    /// Every file in the working tree that isn't ignored: tracked files plus untracked
    /// ones not excluded by `.gitignore`, sorted. New files an agent just wrote count.
    fn files(&self) -> Result<Vec<RepoPath>>;

    /// Store the current working-tree content of `path` and return its blob id, or
    /// `None` when the file doesn't exist (it was deleted).
    fn snapshot(&self, path: &RepoPath) -> Result<Option<BlobId>>;

    /// The blob of `path` in `commit`, or `None` when the file isn't in that commit.
    fn blob_at(&self, commit: &CommitId, path: &RepoPath) -> Result<Option<BlobId>>;

    /// Whether a blob is still available (unreferenced blobs can be garbage collected).
    fn blob_exists(&self, blob: &BlobId) -> Result<bool>;

    /// Hunks from `old` to `new`; `None` stands for an empty (absent) file.
    fn diff_blobs(&self, old: Option<&BlobId>, new: Option<&BlobId>) -> Result<Vec<Hunk>>;

    /// Hunks in the working-tree file compared with `base` (or with an empty file when
    /// `base` is `None` or the file isn't in it).
    fn changed_hunks(&self, base: Option<&CommitId>, path: &RepoPath) -> Result<Vec<Hunk>> {
        let old = match base {
            Some(commit) => self.blob_at(commit, path)?,
            None => None,
        };
        let new = self.snapshot(path)?;
        self.diff_blobs(old.as_ref(), new.as_ref())
    }

    /// Hunks from a stored blob to the current working-tree file.
    fn diff_blob_to_worktree(&self, blob: &BlobId, path: &RepoPath) -> Result<Vec<Hunk>> {
        let current = self.snapshot(path)?;
        self.diff_blobs(Some(blob), current.as_ref())
    }

    /// Every changed file's working-tree hunks versus `base`, unchanged files omitted. The
    /// default diffs file by file; a backend can, and `GitCli` does, diff the whole working
    /// tree at once, which matters on large repositories.
    fn working_tree_changes(&self, base: Option<&CommitId>) -> Result<FileDiffs> {
        let mut changes = Vec::new();
        for path in self.files()? {
            let hunks = self.file_diff(base, &path)?;
            if !hunks.is_empty() {
                changes.push((path, hunks));
            }
        }
        Ok(changes)
    }

    /// The working tree versus the branch's base and versus HEAD. The default asks for each
    /// part in turn; `GitCli` overrides it to ask git as little as possible.
    fn branch_diff(&self) -> Result<BranchDiff> {
        let head = self.head()?;
        let uncommitted = self.working_tree_changes(head.as_ref())?;
        let base = self.branch_base()?;
        let changes = match &base {
            Some(base) => self.working_tree_changes(Some(&base.commit))?,
            None => uncommitted.clone(),
        };
        Ok(BranchDiff {
            head,
            base,
            changes,
            uncommitted,
        })
    }

    /// Like [`branch_diff`](Self::branch_diff), but measured from `base` instead of where
    /// the branch left the default branch: an agent run's work since the commit it started
    /// from (ADR 0028), even when that was a feature branch.
    fn diff_since(&self, base: BranchBase) -> Result<BranchDiff> {
        let head = self.head()?;
        let uncommitted = self.working_tree_changes(head.as_ref())?;
        let changes = self.working_tree_changes(Some(&base.commit))?;
        Ok(BranchDiff {
            head,
            base: Some(base),
            changes,
            uncommitted,
        })
    }

    /// Where the current branch split off the default branch, or `None` when HEAD *is* the
    /// default branch's tip (or behind it), no default branch is found, or the backend
    /// doesn't know branches. The default knows none.
    fn branch_base(&self) -> Result<Option<BranchBase>> {
        Ok(None)
    }

    /// Whether tracked files have changes that aren't committed (untracked files don't
    /// count). An agent run in a new worktree starts from HEAD and wouldn't see them.
    fn has_uncommitted_changes(&self) -> Result<bool> {
        Ok(!self.working_tree_changes(self.head()?.as_ref())?.is_empty())
    }

    /// Check out HEAD on a new branch `branch` in a new working tree at `path`, so an agent
    /// can work without touching this one (ADR 0027). The default backend can't.
    fn add_worktree(&self, path: &Path, branch: &str) -> Result<()> {
        let _ = (path, branch);
        Err(crate::Error::Git {
            command: "worktree add".to_owned(),
            stderr: "this backend has no worktrees".to_owned(),
        })
    }

    /// Remove a worktree made by [`add_worktree`](Self::add_worktree) and delete its branch,
    /// but only when they carry nothing: no changed or new files (ignored ones aside) and no
    /// commits beyond `base`, the commit it started from. Anything else is kept and the
    /// reason returned, so no work is ever thrown away. The default backend can't.
    fn remove_empty_worktree(
        &self,
        path: &Path,
        branch: &str,
        base: &CommitId,
    ) -> Result<WorktreeCleanup> {
        let _ = (path, branch, base);
        Err(crate::Error::Git {
            command: "worktree remove".to_owned(),
            stderr: "this backend has no worktrees".to_owned(),
        })
    }

    /// Untracked files that aren't ignored, sorted. The default knows none.
    fn untracked(&self) -> Result<Vec<RepoPath>> {
        Ok(Vec::new())
    }

    /// Which of `paths` the repository ignores (build output, `.gitignore`d files), in no
    /// particular order. Tracked files are never ignored. The default ignores nothing.
    fn ignored(&self, paths: &[RepoPath]) -> Result<Vec<RepoPath>> {
        let _ = paths;
        Ok(Vec::new())
    }

    /// Commit every change to tracked files plus the new files in `new_files`, with
    /// `message`, on the current branch; other untracked files (build output a repo forgot
    /// to ignore) stay out. `None` when there was nothing to commit. Used for an agent run's
    /// own worktree, never for the user's checkout. The default backend can't.
    fn commit_changes(&self, message: &str, new_files: &[RepoPath]) -> Result<Option<CommitId>> {
        let _ = (message, new_files);
        Err(crate::Error::Git {
            command: "commit".to_owned(),
            stderr: "this backend can't commit".to_owned(),
        })
    }

    /// The commit `rev` (a branch, tag or id) names, or `None` when it names none. The
    /// default backend knows no names.
    fn resolve(&self, rev: &str) -> Result<Option<CommitId>> {
        let _ = rev;
        Ok(None)
    }

    /// The newest commit both `a` and `b` have, or `None` when they share none. The default
    /// backend doesn't know history.
    fn merge_base(&self, a: &CommitId, b: &CommitId) -> Result<Option<CommitId>> {
        let _ = (a, b);
        Ok(None)
    }

    /// A blob's content as text (invalid UTF-8 replaced). The default backend can't read
    /// blobs.
    fn blob_text(&self, blob: &BlobId) -> Result<String> {
        let _ = blob;
        Err(crate::Error::Git {
            command: "cat-file".to_owned(),
            stderr: "this backend can't read blobs".to_owned(),
        })
    }

    /// One file's diff between two commits, with removed text: what a finished agent run
    /// changed once its worktree is gone (ADR 0027). The default diffs the blobs, without
    /// removed text.
    fn diff_commits(
        &self,
        old: &CommitId,
        new: &CommitId,
        path: &RepoPath,
    ) -> Result<Vec<DiffHunk>> {
        let (a, b) = (self.blob_at(old, path)?, self.blob_at(new, path)?);
        Ok(self
            .diff_blobs(a.as_ref(), b.as_ref())?
            .into_iter()
            .map(|hunk| DiffHunk {
                hunk,
                removed: Vec::new(),
            })
            .collect())
    }

    /// One file's diff from `base` (an empty file when `None`) to the working tree, with
    /// removed text. The default has no removed text; `GitCli` fills it in.
    fn file_diff(&self, base: Option<&CommitId>, path: &RepoPath) -> Result<Vec<DiffHunk>> {
        Ok(self
            .changed_hunks(base, path)?
            .into_iter()
            .map(|hunk| DiffHunk {
                hunk,
                removed: Vec::new(),
            })
            .collect())
    }
}

/// What [`ChangeStore::remove_empty_worktree`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeCleanup {
    /// Worktree and branch are gone.
    Removed,
    /// Kept: it has changed or new files.
    HasChanges,
    /// Kept: its branch has commits beyond the base.
    HasCommits,
}

/// Parse a single-file unified diff (as from `git diff -U0 -- <path>`) into hunks with
/// their removed lines' text.
pub fn parse_diff_hunks(diff: &str) -> Vec<DiffHunk> {
    let mut hunks = Vec::new();
    parse_diff(diff, |line| match line {
        DiffLine::Hunk(hunk) => hunks.push(DiffHunk {
            hunk,
            removed: Vec::new(),
        }),
        DiffLine::Removed(text) => push_removed(&mut hunks, text),
        DiffLine::File(_) => {}
    });
    hunks
}

/// Split a multi-file unified diff (as from `git diff -U0`) into each file's hunks with
/// their removed text, keyed by its new path. Deleted files are left out: there is nothing
/// in the working tree to attribute or show.
pub fn parse_file_diffs(diff: &str) -> Vec<(String, Vec<DiffHunk>)> {
    let mut files: Vec<(String, Vec<DiffHunk>)> = Vec::new();
    let mut deleted = false;
    parse_diff(diff, |line| match line {
        DiffLine::File(path) => {
            deleted = path.is_none();
            if let Some(path) = path {
                files.push((path.into_owned(), Vec::new()));
            }
        }
        _ if deleted => {}
        DiffLine::Hunk(hunk) => {
            if let Some((_, hunks)) = files.last_mut() {
                hunks.push(DiffHunk {
                    hunk,
                    removed: Vec::new(),
                });
            }
        }
        DiffLine::Removed(text) => {
            if let Some((_, hunks)) = files.last_mut() {
                push_removed(hunks, text);
            }
        }
    });
    files.retain(|(_, hunks)| !hunks.is_empty());
    files
}

fn push_removed(hunks: &mut [DiffHunk], text: &str) {
    if let Some(h) = hunks.last_mut() {
        h.removed.push(text.to_owned());
    }
}

/// The parts of a unified diff we use.
enum DiffLine<'a> {
    /// A file's new path, or `None` when the file was deleted. Owned only when git quoted it.
    File(Option<Cow<'a, str>>),
    Hunk(Hunk),
    Removed(&'a str),
}

/// Walk a unified diff. Each hunk header announces how many `-` and `+` lines follow, so
/// exactly that many are consumed as content: a removed line that itself starts with
/// `@@ ` or `--- ` is never mistaken for a header. A trailing `\r` (CRLF files) is dropped.
fn parse_diff<'a>(diff: &'a str, mut emit: impl FnMut(DiffLine<'a>)) {
    let (mut old_left, mut new_left) = (0u32, 0u32);
    for line in diff.lines() {
        if old_left > 0 || new_left > 0 {
            if let Some(text) = line.strip_prefix('-') {
                old_left = old_left.saturating_sub(1);
                emit(DiffLine::Removed(text.strip_suffix('\r').unwrap_or(text)));
                continue;
            }
            if line.starts_with('+') {
                new_left = new_left.saturating_sub(1);
                continue;
            }
            if line.starts_with('\\') {
                continue; // "\ No newline at end of file"
            }
            // Anything else means the counts were off; resynchronise on headers.
            (old_left, new_left) = (0, 0);
        }
        if let Some(path) = line.strip_prefix("+++ ") {
            // Git ends a path that has spaces with a tab.
            let path = path.strip_suffix('\t').unwrap_or(path);
            emit(DiffLine::File((path != "/dev/null").then(
                || match unquote_c_path(path) {
                    Cow::Borrowed(p) => Cow::Borrowed(p.strip_prefix("b/").unwrap_or(p)),
                    Cow::Owned(p) => Cow::Owned(p.strip_prefix("b/").unwrap_or(&p).to_owned()),
                },
            )));
        } else if let Some(hunk) = parse_hunk_header(line) {
            (old_left, new_left) = (hunk.old_lines, hunk.new_lines);
            emit(DiffLine::Hunk(hunk));
        }
    }
}

/// Undo git's C-style quoting of a path (`"b/we\"ird.cs"`). Git quotes a path that has a
/// `"`, a `\\` or a control character even with `core.quotepath=off` (which only stops it
/// escaping non-ASCII bytes), spelling bytes as octal escapes (`\\303\\251`). An unquoted path is
/// returned as it is.
pub(crate) fn unquote_c_path(path: &str) -> Cow<'_, str> {
    let Some(inner) = path
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return Cow::Borrowed(path);
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut rest = inner.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        let Some((&code, tail)) = rest.split_first() else {
            bytes.push(b'\\');
            break;
        };
        rest = tail;
        let plain = match code {
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b'f' => Some(0x0c),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(0x0b),
            b'0'..=b'7' => None,
            other => Some(other), // `\"` and `\\`
        };
        match plain {
            Some(b) => bytes.push(b),
            None => {
                // Up to three octal digits, the first already read.
                let mut value = u32::from(code - b'0');
                for _ in 0..2 {
                    match rest.split_first() {
                        Some((&d @ b'0'..=b'7', tail)) => {
                            value = value * 8 + u32::from(d - b'0');
                            rest = tail;
                        }
                        _ => break,
                    }
                }
                bytes.push(value as u8);
            }
        }
    }
    Cow::Owned(String::from_utf8_lossy(&bytes).into_owned())
}

/// Parse the hunk headers of a unified diff (`@@ -a,b +c,d @@`). Counts default to 1
/// when omitted, as in git's output.
pub fn parse_hunk_headers(diff: &str) -> Vec<Hunk> {
    diff.lines().filter_map(parse_hunk_header).collect()
}

fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let (old_start, old_lines) = parse_range(old)?;
    let (new_start, new_lines) = parse_range(new)?;
    Some(Hunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
    })
}

fn parse_range(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_hunk_headers() {
        let diff = "\
diff --git a/x b/x
index 1111111..2222222 100644
--- a/x
+++ b/x
@@ -0,0 +1,2 @@
+new
+lines
@@ -5 +7 @@ fn context()
-old
+new
@@ -10,3 +11,0 @@
-a
-b
-c
";
        assert_eq!(
            parse_hunk_headers(diff),
            vec![
                Hunk {
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: 2
                },
                Hunk {
                    old_start: 5,
                    old_lines: 1,
                    new_start: 7,
                    new_lines: 1
                },
                Hunk {
                    old_start: 10,
                    old_lines: 3,
                    new_start: 11,
                    new_lines: 0
                },
            ]
        );
    }

    #[test]
    fn ignores_lines_that_merely_look_like_headers() {
        assert!(parse_hunk_headers("+@@ -1 +1 @@\n@@ garbage @@\n").is_empty());
    }

    #[test]
    fn splits_a_multi_file_diff_by_new_path() {
        let diff = "\
diff --git a/src/A.cs b/src/A.cs
index 1111111..2222222 100644
--- a/src/A.cs
+++ b/src/A.cs
@@ -5 +5 @@
-old
+new
diff --git a/src/B.cs b/src/B.cs
index 3333333..4444444 100644
--- a/src/B.cs
+++ b/src/B.cs
@@ -0,0 +1,3 @@
+one
+two
+three
";
        let files = parse_file_diffs(diff);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].0, "src/A.cs");
        assert_eq!(
            files[0].1,
            vec![DiffHunk {
                hunk: Hunk {
                    old_start: 5,
                    old_lines: 1,
                    new_start: 5,
                    new_lines: 1
                },
                removed: vec!["old".to_owned()],
            }]
        );
        assert_eq!(files[1].0, "src/B.cs");
        assert_eq!(
            files[1].1[0].hunk.new_side(),
            crate::model::LineRange::new(1, 3).unwrap()
        );
    }

    #[test]
    fn a_deletion_contributes_no_new_side_file() {
        let diff = "\
diff --git a/gone.cs b/gone.cs
deleted file mode 100644
index 5555555..0000000
--- a/gone.cs
+++ /dev/null
@@ -1,2 +0,0 @@
-a
-b
";
        assert!(parse_file_diffs(diff).is_empty());
    }

    #[test]
    fn deletions_between_files_spaces_and_header_like_content_stay_apart() {
        // A deleted file's lines must not land on the file before it, git's tab after a
        // path with spaces is dropped, and removed "-- x" reads as content.
        let diff = "\
--- a/first.cs
+++ b/first.cs
@@ -1 +1 @@
--- looks like a header
+++ also looks like one
--- a/gone.cs
+++ /dev/null
@@ -1 +0,0 @@
-gone
--- a/My File.cs\t
+++ b/My File.cs\t
@@ -2 +2 @@
-old
+new
";
        let files = parse_file_diffs(diff);
        let names: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names, vec!["first.cs", "My File.cs"]);
        assert_eq!(files[0].1.len(), 1);
        assert_eq!(files[0].1[0].removed, vec!["-- looks like a header"]);
        assert_eq!(files[1].1[0].removed, vec!["old"]);
    }

    #[test]
    fn added_content_that_looks_like_a_header_is_not_one() {
        // A `-U0` hunk whose added line literally begins with "++ b/": the `+++ ` line is
        // real content, not a file header, because no `--- ` precedes it.
        let diff = "\
diff --git a/x b/x
--- a/x
+++ b/x
@@ -0,0 +1,1 @@
+++ b/not-a-file
";
        let files = parse_file_diffs(diff);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "x");
        assert_eq!(files[0].1.len(), 1);
    }

    #[test]
    fn diff_hunks_carry_removed_text() {
        // A change, a pure deletion whose removed line looks like a header, a pure
        // addition, and CRLF content.
        let diff = "\
diff --git a/x b/x
index 1..2 100644
--- a/x
+++ b/x
@@ -2 +2 @@ fn a()
-old two\r
+new two\r
@@ -5,2 +4,0 @@
-@@ -1 +1 @@
--- not a header
@@ -9,0 +8,2 @@
+added one
+added two
\\ No newline at end of file
";
        let hunks = parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 3);
        assert_eq!(hunks[0].removed, vec!["old two"]);
        assert_eq!(hunks[0].hunk.new_start, 2);
        assert_eq!(hunks[1].removed, vec!["@@ -1 +1 @@", "-- not a header"]);
        assert_eq!(hunks[1].hunk.new_lines, 0);
        assert!(hunks[2].removed.is_empty());
        assert_eq!((hunks[2].hunk.new_start, hunks[2].hunk.new_lines), (8, 2));
    }

    #[test]
    fn c_quoted_paths_are_unescaped() {
        assert_eq!(unquote_c_path("plain/path.cs"), "plain/path.cs");
        assert_eq!(unquote_c_path(r#""b/we\"ird.cs""#), "b/we\"ird.cs");
        assert_eq!(unquote_c_path(r#""a\\b\tc""#), "a\\b\tc");
        assert_eq!(unquote_c_path(r#""caf\303\251.cs""#), "café.cs");
    }
}
