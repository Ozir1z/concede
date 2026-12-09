//! Turning editor hook payloads into captures (ADR 0007).
//!
//! Only Claude Code for now. The payload format was checked against real PostToolUse
//! runs (fixtures in `tests/fixtures/claude-code/`), not assumed:
//!
//! - `tool_input.file_path` (or `notebook_path`) is the absolute path that was edited.
//! - `tool_response.structuredPatch` holds the applied patch **with context lines**, so
//!   the exact changed lines are recovered from the `-`/`+` markers.
//! - `Write` creating a new file sends an empty `structuredPatch`; the caller falls back
//!   to diffing with git.
//! - The payload carries `session_id` but no model name.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

use crate::concede::NewCapture;
use crate::model::{AgentInfo, Hunk};
use crate::reads::ReadKind;

/// The agent tool name recorded for Claude Code captures.
pub const CLAUDE_CODE: &str = "claude-code";

/// Claude Code's tools that change a file (the matcher in `docs/capture.md`).
const EDIT_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// The parts of a Claude Code PostToolUse payload we use. Unknown fields are ignored,
/// so new fields in future Claude Code versions don't break capturing.
#[derive(Debug, Deserialize)]
struct PostToolUse {
    #[serde(default)]
    session_id: Option<String>,
    /// The agent's working directory: search results name files relative to it.
    #[serde(default)]
    cwd: Option<String>,
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
    #[serde(default)]
    tool_response: Value,
}

/// One hunk of `structuredPatch` (unified diff with context).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchHunk {
    old_start: u32,
    new_start: u32,
    lines: Vec<String>,
}

/// Parse a Claude Code PostToolUse payload. Returns `Ok(None)` for tools that don't
/// edit a file (nothing to capture).
pub fn claude_code_capture(payload: &str) -> Result<Option<NewCapture>, serde_json::Error> {
    let event: PostToolUse = serde_json::from_str(payload)?;
    // Only edits are captures. `Read` also has a `file_path`; with a broad hook matcher
    // (`*`) it would otherwise record a file's uncommitted changes as the agent's edit.
    if !EDIT_TOOLS.contains(&event.tool_name.as_str()) {
        return Ok(None);
    }
    let path = ["file_path", "notebook_path"]
        .iter()
        .find_map(|key| event.tool_input.get(key).and_then(Value::as_str))
        .filter(|p| !p.is_empty());
    let Some(path) = path else { return Ok(None) };

    let hunks = event
        .tool_response
        .get("structuredPatch")
        .cloned()
        .and_then(|patch| serde_json::from_value::<Vec<PatchHunk>>(patch).ok())
        .map(|patch| {
            patch
                .iter()
                .flat_map(zero_context_hunks)
                .collect::<Vec<_>>()
        })
        .filter(|hunks| !hunks.is_empty());

    Ok(Some(NewCapture {
        agent: AgentInfo {
            tool: CLAUDE_CODE.into(),
            model: None,
            session: event.session_id,
        },
        tool_name: event.tool_name,
        path: PathBuf::from(path),
        hunks,
    }))
}

/// Claude Code's tools that show the agent code (ADR 0024). `Glob` only lists names.
const READ_TOOLS: [&str; 2] = ["Read", "Grep"];

/// One file a read-type tool showed the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRead {
    /// As the payload names it: absolute, or relative to `cwd` (search results).
    pub path: PathBuf,
    pub kind: ReadKind,
    /// The lines it saw (1-based, inclusive), when not the whole file.
    pub lines: Option<(u32, u32)>,
}

/// What a `Read` or `Grep` showed the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReads {
    pub session: Option<String>,
    pub tool: String,
    pub files: Vec<HookRead>,
}

/// Parse a Claude Code PostToolUse payload of a tool that shows code: `Read` (the file,
/// and its lines when only part was read) and `Grep` (files whose names it listed as
/// searched; files whose lines it printed as opened at those lines). `Ok(None)` for
/// other tools. Checked against real payloads (`post-tool-use-read-range.json`,
/// `-grep-files.json`, `-grep-content.json`).
pub fn claude_code_reads(payload: &str) -> Result<Option<HookReads>, serde_json::Error> {
    let event: PostToolUse = serde_json::from_str(payload)?;
    if !READ_TOOLS.contains(&event.tool_name.as_str()) {
        return Ok(None);
    }
    let cwd = event.cwd.as_deref().map(PathBuf::from);
    let resolve = |name: &str| match &cwd {
        Some(cwd) if !std::path::Path::new(name).is_absolute() => cwd.join(name),
        _ => PathBuf::from(name),
    };
    let response = &event.tool_response;
    let mut files = Vec::new();
    if event.tool_name == "Read" {
        let path = event
            .tool_input
            .get("file_path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty());
        if let Some(path) = path {
            files.push(HookRead {
                path: resolve(path),
                kind: ReadKind::Opened,
                lines: read_lines(response.get("file").unwrap_or(&Value::Null)),
            });
        }
    } else if response.get("mode").and_then(Value::as_str) == Some("content") {
        let text = response
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut by_file: Vec<(String, Vec<u32>)> = Vec::new();
        for (name, line) in text.lines().filter_map(grep_line) {
            let at = match by_file.iter().position(|(n, _)| n == name) {
                Some(i) => i,
                None => {
                    by_file.push((name.to_owned(), Vec::new()));
                    by_file.len() - 1
                }
            };
            by_file[at].1.extend(line);
        }
        for (name, mut lines) in by_file {
            lines.sort_unstable();
            lines.dedup();
            let path = resolve(&name);
            if lines.is_empty() {
                // Printed without line numbers: it saw some of the text, not where.
                files.push(HookRead {
                    path,
                    kind: ReadKind::Opened,
                    lines: None,
                });
                continue;
            }
            for (start, end) in runs(&lines) {
                files.push(HookRead {
                    path: path.clone(),
                    kind: ReadKind::Opened,
                    lines: Some((start, end)),
                });
            }
        }
    } else {
        for name in response
            .get("filenames")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            files.push(HookRead {
                path: resolve(name),
                kind: ReadKind::Searched,
                lines: None,
            });
        }
    }
    Ok(Some(HookReads {
        session: event.session_id,
        tool: event.tool_name,
        files,
    }))
}

/// The lines a `Read` returned (`file.startLine`, `numLines`, `totalLines`); `None` when
/// it was the whole file or the payload doesn't say.
fn read_lines(file: &Value) -> Option<(u32, u32)> {
    let n = |key: &str| file.get(key).and_then(Value::as_u64).map(|v| v as u32);
    let (start, count) = (n("startLine")?, n("numLines")?);
    let whole = start <= 1 && n("totalLines").is_some_and(|total| count >= total);
    (count > 0 && !whole).then(|| (start.max(1), start.max(1) + count - 1))
}

/// A `Grep` content line, `path:12:text` (with `-n`) or `path:text`: the path and the
/// line number if there is one. Context lines (`path-12-text`) and separators are skipped
/// by the caller finding no file there.
fn grep_line(line: &str) -> Option<(&str, Option<u32>)> {
    // A Windows drive (`C:\…`) isn't the separator.
    let skip = if line.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    let colon = line[skip..].find(':')? + skip;
    let (name, rest) = (&line[..colon], &line[colon + 1..]);
    if name.is_empty() {
        return None;
    }
    let number = rest
        .split_once(':')
        .and_then(|(n, _)| n.parse::<u32>().ok())
        .filter(|&n| n > 0);
    Some((name, number))
}

/// Sorted line numbers as runs of consecutive lines.
fn runs(lines: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &line in lines {
        match out.last_mut() {
            Some((_, end)) if *end + 1 == line => *end = line,
            _ => out.push((line, line)),
        }
    }
    out
}

/// Split one context hunk into `-U0` hunks: each run of consecutive `-`/`+` lines is one
/// hunk, positioned with unified-diff conventions (a zero-length side points at the line
/// it follows).
fn zero_context_hunks(patch: &PatchHunk) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let (mut old, mut new) = (patch.old_start, patch.new_start);
    let mut current: Option<Hunk> = None;

    let flush = |current: &mut Option<Hunk>, hunks: &mut Vec<Hunk>| {
        if let Some(mut h) = current.take() {
            if h.old_lines == 0 {
                h.old_start = h.old_start.saturating_sub(1);
            }
            if h.new_lines == 0 {
                h.new_start = h.new_start.saturating_sub(1);
            }
            hunks.push(h);
        }
    };

    for line in &patch.lines {
        let start = || Hunk {
            old_start: old,
            old_lines: 0,
            new_start: new,
            new_lines: 0,
        };
        match line.chars().next() {
            Some('-') => {
                current.get_or_insert_with(start).old_lines += 1;
                old += 1;
            }
            Some('+') => {
                current.get_or_insert_with(start).new_lines += 1;
                new += 1;
            }
            // "\ No newline at end of file" refers to the previous line; it isn't a line.
            Some('\\') => {}
            // Context (' ') or anything unexpected: the run of changes ends here.
            _ => {
                flush(&mut current, &mut hunks);
                old += 1;
                new += 1;
            }
        }
    }
    flush(&mut current, &mut hunks);
    hunks
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDIT: &str = include_str!("../tests/fixtures/claude-code/post-tool-use-edit.json");
    const WRITE_CREATE: &str =
        include_str!("../tests/fixtures/claude-code/post-tool-use-write-create.json");

    fn patch(old_start: u32, new_start: u32, lines: &[&str]) -> PatchHunk {
        PatchHunk {
            old_start,
            new_start,
            lines: lines.iter().map(|l| l.to_string()).collect(),
        }
    }

    fn h(old_start: u32, old_lines: u32, new_start: u32, new_lines: u32) -> Hunk {
        Hunk {
            old_start,
            old_lines,
            new_start,
            new_lines,
        }
    }

    #[test]
    fn real_edit_payload_becomes_a_one_line_hunk() {
        let capture = claude_code_capture(EDIT).unwrap().unwrap();
        assert_eq!(capture.tool_name, "Edit");
        assert_eq!(capture.path, PathBuf::from("/repo/notes.txt"));
        assert_eq!(capture.agent.tool, "claude-code");
        assert_eq!(
            capture.agent.session.as_deref(),
            Some("00000000-0000-4000-8000-000000000001")
        );
        assert_eq!(capture.agent.model, None);
        assert_eq!(capture.hunks, Some(vec![h(3, 1, 3, 1)]));
    }

    #[test]
    fn real_write_create_payload_has_no_hunks_so_git_decides() {
        let capture = claude_code_capture(WRITE_CREATE).unwrap().unwrap();
        assert_eq!(capture.tool_name, "Write");
        assert_eq!(capture.path, PathBuf::from("/repo/hello.txt"));
        assert_eq!(capture.hunks, None);
    }

    #[test]
    fn tools_without_a_file_are_ignored_and_garbage_is_an_error() {
        let bash = r#"{"session_id":"s","tool_name":"Bash","tool_input":{"command":"ls"}}"#;
        assert!(claude_code_capture(bash).unwrap().is_none());
        let read = r#"{"tool_name":"Read","tool_input":{"file_path":"/r/a.cs"}}"#;
        assert!(
            claude_code_capture(read).unwrap().is_none(),
            "a read isn't an edit"
        );
        assert!(claude_code_capture("not json").is_err());
    }

    const READ_RANGE: &str =
        include_str!("../tests/fixtures/claude-code/post-tool-use-read-range.json");
    const GREP_FILES: &str =
        include_str!("../tests/fixtures/claude-code/post-tool-use-grep-files.json");
    const GREP_CONTENT: &str =
        include_str!("../tests/fixtures/claude-code/post-tool-use-grep-content.json");
    const GLOB: &str = include_str!("../tests/fixtures/claude-code/post-tool-use-glob.json");

    #[test]
    fn a_partial_read_records_its_lines() {
        let reads = claude_code_reads(READ_RANGE).unwrap().unwrap();
        assert_eq!(reads.tool, "Read");
        assert_eq!(
            reads.session.as_deref(),
            Some("00000000-0000-4000-8000-000000000002")
        );
        assert_eq!(reads.files.len(), 1);
        let file = &reads.files[0];
        assert!(file.path.ends_with("CatalogItem.cs"), "{:?}", file.path);
        assert_eq!(file.kind, ReadKind::Opened);
        assert_eq!(file.lines, Some((30, 45)));
    }

    #[test]
    fn grep_lists_searched_files_or_opens_the_lines_it_printed() {
        let reads = claude_code_reads(GREP_FILES).unwrap().unwrap();
        assert_eq!(reads.files.len(), 3);
        assert!(reads.files.iter().all(|f| f.kind == ReadKind::Searched));
        // Relative names are resolved against the payload's cwd.
        assert!(
            reads.files[1]
                .path
                .ends_with("UpdateCatalogItemEndpoint.cs")
        );
        assert!(reads.files[1].path.starts_with("C:"));

        let reads = claude_code_reads(GREP_CONTENT).unwrap().unwrap();
        assert_eq!(reads.files.len(), 3, "{:?}", reads.files);
        assert!(reads.files.iter().all(|f| f.kind == ReadKind::Opened));
        assert_eq!(reads.files[0].lines, Some((7, 7)));
        assert!(reads.files[0].path.ends_with("CatalogItem.cs"));
        assert!(claude_code_reads(GLOB).unwrap().is_none(), "names only");
        assert!(claude_code_reads(EDIT).unwrap().is_none());
    }

    #[test]
    fn grep_lines_and_runs() {
        assert_eq!(
            grep_line("src/A.cs:12:x = a ? b : c"),
            Some(("src/A.cs", Some(12)))
        );
        assert_eq!(grep_line("src/A.cs:var x"), Some(("src/A.cs", None)));
        assert_eq!(grep_line("C:/r/A.cs:3:x"), Some(("C:/r/A.cs", Some(3))));
        assert_eq!(grep_line("--"), None);
        assert_eq!(runs(&[1, 2, 3, 7, 9, 10]), [(1, 3), (7, 7), (9, 10)]);
        let whole = serde_json::json!({"startLine": 1, "numLines": 80, "totalLines": 80});
        assert_eq!(read_lines(&whole), None);
        let part = serde_json::json!({"startLine": 1, "numLines": 20, "totalLines": 80});
        assert_eq!(read_lines(&part), Some((1, 20)));
    }

    #[test]
    fn notebook_edits_use_notebook_path() {
        let nb = r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"/r/a.ipynb"}}"#;
        let capture = claude_code_capture(nb).unwrap().unwrap();
        assert_eq!(capture.path, PathBuf::from("/r/a.ipynb"));
        assert_eq!(capture.agent.session, None);
    }

    #[test]
    fn splits_context_hunks_into_runs_of_changes() {
        // Replace line 3, insert 2 lines after old line 5, delete old line 7.
        let p = patch(
            1,
            1,
            &[
                " 1", " 2", "-3", "+three", " 4", " 5", "+a", "+b", " 6", "-7", " 8",
            ],
        );
        assert_eq!(
            zero_context_hunks(&p),
            vec![h(3, 1, 3, 1), h(5, 0, 6, 2), h(7, 1, 8, 0)]
        );
    }

    #[test]
    fn changes_at_the_top_and_missing_final_newline() {
        let top = patch(1, 1, &["+header", " 1", " 2"]);
        assert_eq!(zero_context_hunks(&top), vec![h(0, 0, 1, 1)]);

        let no_newline = patch(
            4,
            4,
            &[
                " 4",
                "-5",
                "\\ No newline at end of file",
                "+five",
                "\\ No newline at end of file",
            ],
        );
        assert_eq!(zero_context_hunks(&no_newline), vec![h(5, 1, 5, 1)]);

        let delete_first = patch(1, 1, &["-1", " 2"]);
        assert_eq!(zero_context_hunks(&delete_first), vec![h(1, 1, 0, 0)]);
    }
}
