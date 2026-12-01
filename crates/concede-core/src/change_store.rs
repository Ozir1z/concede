//! Version-control access behind one trait, so the engine can be swapped (ADR 0006).
//!
//! The required methods are small primitives; the higher-level operations named in the
//! ADR (`changed_hunks`, `diff_blob_to_worktree`) are provided on top of them, so a
//! second engine (Jujutsu, gix) only implements the primitives.

use std::path::Path;

use crate::error::Result;
use crate::model::{BlobId, CommitId, Hunk, RepoPath};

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

    /// Every changed file's working-tree hunks versus `base` (new-side spans), unchanged
    /// files omitted. The default diffs file by file; a backend can — and `GitCli` does —
    /// override it to diff the whole working tree at once, which matters on large
    /// repositories (one process, not four or five per file).
    fn working_tree_changes(&self, base: Option<&CommitId>) -> Result<Vec<(RepoPath, Vec<Hunk>)>> {
        let mut changes = Vec::new();
        for path in self.files()? {
            let hunks = self.changed_hunks(base, &path)?;
            if !hunks.is_empty() {
                changes.push((path, hunks));
            }
        }
        Ok(changes)
    }
}

/// Parse the hunk headers of a unified diff (`@@ -a,b +c,d @@`). Counts default to 1
/// when omitted, as in git's output.
pub fn parse_hunk_headers(diff: &str) -> Vec<Hunk> {
    diff.lines().filter_map(parse_hunk_header).collect()
}

/// Split a multi-file unified diff (as from `git diff -U0`) into each file's new-side hunks,
/// keyed by its new path. Files shown only as a deletion (`+++ /dev/null`) are left out —
/// there are no new-side lines to attribute. A `+++ ` line only counts as a file header when
/// it follows a `--- ` line, so a `-U0` content line that happens to begin with `++ ` isn't
/// mistaken for one. Paths keep git's spelling (the unquoted form covers our C# sources).
pub fn parse_file_hunks(diff: &str) -> Vec<(String, Vec<Hunk>)> {
    let mut files: Vec<(String, Vec<Hunk>)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut prev_was_old_header = false;
    for line in diff.lines() {
        if prev_was_old_header && line.starts_with("+++ ") {
            let rest = &line["+++ ".len()..];
            current = if rest == "/dev/null" {
                None
            } else {
                let path = rest.strip_prefix("b/").unwrap_or(rest).to_owned();
                files.push((path, Vec::new()));
                Some(files.len() - 1)
            };
        } else if let (true, Some(i), Some(hunk)) =
            (line.starts_with("@@ "), current, parse_hunk_header(line))
        {
            files[i].1.push(hunk);
        }
        prev_was_old_header = line.starts_with("--- ");
    }
    files.retain(|(_, hunks)| !hunks.is_empty());
    files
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
        let files = parse_file_hunks(diff);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].0, "src/A.cs");
        assert_eq!(
            files[0].1,
            vec![Hunk {
                old_start: 5,
                old_lines: 1,
                new_start: 5,
                new_lines: 1
            }]
        );
        assert_eq!(files[1].0, "src/B.cs");
        assert_eq!(
            files[1].1[0].new_side(),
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
        assert!(parse_file_hunks(diff).is_empty());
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
        let files = parse_file_hunks(diff);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "x");
        assert_eq!(files[0].1.len(), 1);
    }
}
