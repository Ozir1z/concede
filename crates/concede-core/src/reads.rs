//! What an agent looked at (close-the-loop step 6, ADR 0024): files it read, and files a
//! search showed it. Next to the edits this says what the AI knew; against the dependency
//! map it shows what it missed (blind spots).
//!
//! Reads come from the capture hook (`concede capture` on `Read` and `Grep`) and are
//! appended to `.concede/reads/<session>.jsonl`, one JSON line per file. That folder is
//! git-ignored: reads are many and local; decisions and captures are what gets committed.
//!
//! "Opened" is a lower bound: a shell command (`cat`, `type`) shows code without a read
//! event, so the UI says "no recorded read", never "never read".

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{LineRange, RepoPath};

/// The folder under `.concede/` holding the reads, one file per session.
pub const READS_DIR: &str = "reads";

/// The line in `.concede/.gitignore` keeping the reads out of git.
pub const READS_DIR_IGNORE: &str = "reads/";

/// How much of a file the agent saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadKind {
    /// Its text (all of it, or `lines`): a `Read`, or a search showing matching lines.
    Opened,
    /// Only that it matched a search (`Grep` listing file names).
    Searched,
}

/// One file an agent looked at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRecord {
    /// When it was recorded (RFC 3339, UTC).
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The tool: `Read`, `Grep`.
    pub tool: String,
    pub path: RepoPath,
    pub kind: ReadKind,
    /// The lines it saw (`[start, end]`, 1-based, inclusive), when not the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<[u32; 2]>,
}

impl ReadRecord {
    /// [`ReadRecord::lines`] as a range, when valid.
    pub fn range(&self) -> Option<LineRange> {
        self.lines
            .and_then(|[start, end]| LineRange::new(start, end).ok())
    }
}

/// The file a session's reads go to. A missing session shares one file.
pub fn reads_file(data_dir: &Path, session: Option<&str>) -> PathBuf {
    let name = session
        .map(|s| {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "no-session".to_owned());
    data_dir.join(READS_DIR).join(format!("{name}.jsonl"))
}

/// Append `records` to their sessions' files under `data_dir` (`.concede/`).
pub fn append_reads(data_dir: &Path, records: &[ReadRecord]) -> Result<()> {
    let mut by_file: BTreeMap<PathBuf, String> = BTreeMap::new();
    for record in records {
        let line = serde_json::to_string(record).map_err(|source| Error::Json {
            path: data_dir.join(READS_DIR),
            source,
        })?;
        let text = by_file
            .entry(reads_file(data_dir, record.session.as_deref()))
            .or_default();
        text.push_str(&line);
        text.push('\n');
    }
    for (path, text) in by_file {
        let io = |source| Error::Io {
            path: path.clone(),
            source,
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(io)?;
        }
        // One write per batch: a hook's lines for one call land together.
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(io)?;
    }
    Ok(())
}

/// Every read recorded under `data_dir`, of the given sessions only when `sessions` is
/// given. Lines that don't parse are skipped (a half-written line, a newer format).
pub fn load_reads(data_dir: &Path, sessions: Option<&[String]>) -> Vec<ReadRecord> {
    let files: Vec<PathBuf> = match sessions {
        Some(sessions) => sessions
            .iter()
            .map(|s| reads_file(data_dir, Some(s)))
            .collect(),
        None => fs::read_dir(data_dir.join(READS_DIR))
            .map(|entries| {
                let mut files: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
                    .collect();
                files.sort();
                files
            })
            .unwrap_or_default(),
    };
    files
        .iter()
        .filter_map(|f| fs::read_to_string(f).ok())
        .flat_map(|text| {
            text.lines()
                .filter_map(|l| serde_json::from_str::<ReadRecord>(l).ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(session: Option<&str>, path: &str, kind: ReadKind) -> ReadRecord {
        ReadRecord {
            at: "2026-12-09T10:00:00Z".to_owned(),
            session: session.map(str::to_owned),
            tool: "Read".to_owned(),
            path: RepoPath::new(path).unwrap(),
            kind,
            lines: None,
        }
    }

    #[test]
    fn reads_round_trip_per_session() {
        let dir = tempfile::tempdir().unwrap();
        let a = record(Some("s-1"), "src/A.cs", ReadKind::Opened);
        let b = record(Some("s-2"), "src/B.cs", ReadKind::Searched);
        let c = record(None, "src/C.cs", ReadKind::Opened);
        append_reads(dir.path(), &[a.clone(), b.clone()]).unwrap();
        append_reads(dir.path(), std::slice::from_ref(&c)).unwrap();
        assert!(dir.path().join("reads/s-1.jsonl").is_file());
        assert!(dir.path().join("reads/no-session.jsonl").is_file());
        assert_eq!(
            load_reads(dir.path(), Some(&["s-1".to_owned()])),
            std::slice::from_ref(&a)
        );
        assert_eq!(load_reads(dir.path(), None).len(), 3);
        // A broken line doesn't hide the rest.
        let file = reads_file(dir.path(), Some("s-1"));
        let mut text = fs::read_to_string(&file).unwrap();
        text.insert_str(0, "{\"half\n");
        fs::write(&file, text).unwrap();
        assert_eq!(load_reads(dir.path(), Some(&["s-1".to_owned()])), [a]);
    }

    #[test]
    fn session_names_stay_inside_the_folder() {
        let dir = Path::new("/r/.concede");
        assert_eq!(
            reads_file(dir, Some("../../x")),
            dir.join("reads").join("______x.jsonl")
        );
        assert_eq!(
            reads_file(dir, Some("")),
            dir.join("reads").join("no-session.jsonl")
        );
    }
}
