//! The fake agent (close-the-loop step 5, ADR 0031): plays a script written in Claude Code's
//! stream format at a human pace, and really makes the script's edits in the run's folder,
//! so the map, the heat and the run's commit behave as with a real agent, without a model
//! or tokens.
//!
//! A script is a stream like the ones `concede run` saves, with paths relative to the
//! repository. While playing, every relative path becomes absolute in the run's folder
//! (the init line's `cwd` too), and `Write`, `Edit` and `MultiEdit` are applied as their
//! line goes out. A path outside the run's folder is never written. An edit that can't be
//! applied (its `old_string` isn't there) is reported in the matching `tool_result`, the way
//! Claude Code reports a failed edit.
//!
//! Started from a map node with no script ([`FakeRunner::for_node`]), it makes its own: read
//! the node's file, search for its name, mark the declaration with a TODO for the intent.
//! That works in any repository, so the app can offer it everywhere.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::agent_team::ClaudeCommand;
use crate::model::RepoPath;

use super::process::{AgentProcess, AgentRunner, RunExit};
use super::stream::relative_to;
use super::target::NodeTarget;

/// The pause before each of the fake agent's turns when nothing else is asked for.
pub const FAKE_PACE: Duration = Duration::from_millis(800);

/// Environment variable overriding [`FAKE_PACE`], in milliseconds.
pub const FAKE_PACE_VAR: &str = "CONCEDE_FAKE_PACE";

/// The pace from `$CONCEDE_FAKE_PACE` (milliseconds), else [`FAKE_PACE`].
pub fn fake_pace() -> Duration {
    std::env::var(FAKE_PACE_VAR)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map_or(FAKE_PACE, Duration::from_millis)
}

/// Plays a script as an agent would, editing files in the command's folder.
#[derive(Debug, Clone)]
pub struct FakeRunner {
    script: Script,
    /// Pause before each assistant turn (tool results and the rest follow at once).
    pub delay: Duration,
}

#[derive(Debug, Clone)]
enum Script {
    Lines(Vec<String>),
    /// Made when the run starts, from the target file as the run's folder has it.
    Node {
        target: NodeTarget,
        intent: String,
    },
}

impl FakeRunner {
    /// A runner for `script`, one stream line per line.
    pub fn new(script: &str) -> Self {
        Self {
            script: Script::Lines(script.lines().map(str::to_owned).collect()),
            delay: Duration::ZERO,
        }
    }

    /// A runner for the script in the file at `path`.
    pub fn from_file(path: &Path) -> std::io::Result<Self> {
        Ok(Self::new(&std::fs::read_to_string(path)?))
    }

    /// A runner that works on `target` in any repository: it reads the file, searches for
    /// the name, and marks the declaration with a TODO comment carrying `intent` (see
    /// [`node_script`]).
    pub fn for_node(target: NodeTarget, intent: &str) -> Self {
        Self {
            script: Script::Node {
                target,
                intent: intent.to_owned(),
            },
            delay: Duration::ZERO,
        }
    }
}

impl AgentRunner for FakeRunner {
    fn start(&self, command: &ClaudeCommand) -> std::io::Result<Box<dyn AgentProcess>> {
        let lines = match &self.script {
            Script::Lines(lines) => lines.clone(),
            Script::Node { target, intent } => {
                let text = target
                    .location
                    .as_ref()
                    .and_then(|l| std::fs::read_to_string(command.cwd.join(l.path.as_str())).ok());
                node_script(target, intent, text.as_deref())
            }
        };
        Ok(Box::new(FakeProcess {
            lines: lines.into_iter(),
            delay: self.delay,
            workdir: command.cwd.clone(),
            failed: HashMap::new(),
        }))
    }
}

/// The fake agent's script for `target`, given its file's `text` (`None`: not found).
/// It reads the file and one type the target uses, searches for the short name, then
/// appends a TODO comment with the intent to the declaration's first line, and says
/// plainly that it is the fake agent. The edit modifies an existing line, so the code that
/// uses the target counts as affected; it never reads those users, so they show as blind
/// spots (ADR 0024).
pub fn node_script(target: &NodeTarget, intent: &str, text: Option<&str>) -> Vec<String> {
    let intent_line = intent.lines().next().unwrap_or("").trim();
    let mut lines = vec![
        serde_json::json!({"type": "system", "subtype": "init", "cwd": ".",
            "session_id": "fake", "model": "fake"})
        .to_string(),
    ];
    let mut turn = 0;
    let mut say = |lines: &mut Vec<String>, mut content: Value| {
        turn += 1;
        if content.get("type").and_then(Value::as_str) == Some("tool_use") {
            content["id"] = Value::String(format!("fake-tool-{turn}"));
        }
        lines.push(
            serde_json::json!({"type": "assistant", "message": {"id": format!("fake-{turn}"),
                "model": "fake", "content": [content]}})
            .to_string(),
        );
        format!("fake-tool-{turn}")
    };
    let text_block = |text: String| serde_json::json!({"type": "text", "text": text});
    let tool = |lines: &mut Vec<String>, id: String, result: &str| {
        lines.push(
            serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result",
                "tool_use_id": id, "content": result}]}})
            .to_string(),
        );
    };
    say(
        &mut lines,
        text_block(format!(
            "I'm the fake agent (no model): I'll act out \"{intent_line}\" on the {} {}.",
            target.kind, target.short
        )),
    );
    let edit = target
        .location
        .as_ref()
        .zip(text)
        .and_then(|(location, text)| {
            let file = location.path.as_str();
            let edit = marker_edit(file, text, location.lines.start, intent_line)?;
            Some((file.to_owned(), edit))
        });
    if let Some(location) = &target.location {
        let id = say(
            &mut lines,
            tool_block(
                "Read",
                serde_json::json!({"file_path": location.path.as_str()}),
            ),
        );
        tool(&mut lines, id, "(file contents)");
    }
    if let Some(used) = target.uses.first() {
        let id = say(
            &mut lines,
            tool_block("Read", serde_json::json!({"file_path": used.path.as_str()})),
        );
        tool(&mut lines, id, "(file contents)");
    }
    let id = say(
        &mut lines,
        tool_block(
            "Grep",
            serde_json::json!({"pattern": target.short, "path": "."}),
        ),
    );
    tool(&mut lines, id, "(matches)");
    let summary = match edit {
        Some((file, (old, new))) => {
            let id = say(
                &mut lines,
                tool_block(
                    "Edit",
                    serde_json::json!({"file_path": file, "old_string": old,
                        "new_string": new}),
                ),
            );
            tool(&mut lines, id, "ok");
            format!(
                "Marked {} with a TODO for \"{intent_line}\". A real agent would do the work.",
                target.short
            )
        }
        None => format!(
            "I couldn't find where {} is declared; nothing changed.",
            target.short
        ),
    };
    say(&mut lines, text_block(summary.clone()));
    lines.push(
        serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
            "result": summary})
        .to_string(),
    );
    lines
}

fn tool_block(name: &str, input: Value) -> Value {
    serde_json::json!({"type": "tool_use", "id": "", "name": name, "input": input})
}

/// The `(old_string, new_string)` that appends a TODO comment for `intent` to `line`
/// (1-based) of `file`: `//` in code, `<!-- -->` in an XML project file. `old_string` grows
/// by following lines until it is unique in `text`.
fn marker_edit(file: &str, text: &str, line: u32, intent: &str) -> Option<(String, String)> {
    let text = text.replace("\r\n", "\n");
    let all: Vec<&str> = text.split('\n').collect();
    let start = (line as usize).checked_sub(1).filter(|&i| i < all.len())?;
    let xml = [".csproj", ".props", ".targets", ".xml"]
        .iter()
        .any(|ext| file.ends_with(ext));
    let mut end = start + 1;
    let mut old = all[start..end].join("\n");
    while text.matches(&old).count() > 1 && end < all.len() {
        end += 1;
        old = all[start..end].join("\n");
    }
    if old.trim().is_empty() || text.matches(&old).count() != 1 {
        return None;
    }
    let first = all[start];
    let note = if xml {
        format!(" <!-- TODO(fake agent): {} -->", intent.replace("--", "-"))
    } else {
        format!(" // TODO(fake agent): {intent}")
    };
    let new = format!("{}{note}{}", first.trim_end(), &old[first.len()..]);
    Some((old, new))
}

struct FakeProcess {
    lines: std::vec::IntoIter<String>,
    delay: Duration,
    workdir: PathBuf,
    /// Tool calls whose edit couldn't be applied, by id: why.
    failed: HashMap<String, String>,
}

impl AgentProcess for FakeProcess {
    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        let line = self.lines.next()?;
        let Ok(mut event) = serde_json::from_str::<Value>(&line) else {
            return Some(Ok(line)); // not JSON: pass it on as a real stream would
        };
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "assistant" && !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        play(&mut event, &self.workdir, &mut self.failed);
        Some(Ok(event.to_string()))
    }

    fn finish(&mut self) -> std::io::Result<RunExit> {
        Ok(RunExit {
            success: true,
            code: Some(0),
            stderr: String::new(),
        })
    }
}

/// Make one stream event real in `workdir`: absolute paths, the init line's `cwd`, the edits
/// of its tool calls, and failed edits reported in their results.
fn play(event: &mut Value, workdir: &Path, failed: &mut HashMap<String, String>) {
    match event.get("type").and_then(Value::as_str) {
        Some("system") => {
            if event.get("subtype").and_then(Value::as_str) == Some("init") {
                event["cwd"] = Value::String(workdir.display().to_string());
            }
        }
        Some("assistant") => {
            for block in content_mut(event) {
                if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                    continue;
                }
                let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                let id = id.to_owned();
                if let Err(why) = tool_use(block, workdir) {
                    failed.insert(id, why);
                }
            }
        }
        Some("user") => {
            for block in content_mut(event) {
                let id = block.get("tool_use_id").and_then(Value::as_str);
                if let Some(why) = id.and_then(|id| failed.remove(id)) {
                    block["is_error"] = Value::Bool(true);
                    block["content"] = Value::String(why);
                }
            }
        }
        _ => {}
    }
}

/// The content blocks of a message event.
fn content_mut(event: &mut Value) -> impl Iterator<Item = &mut Value> {
    event
        .get_mut("message")
        .and_then(|m| m.get_mut("content"))
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
}

/// Make a tool call's paths absolute in `workdir` and apply it if it edits a file.
fn tool_use(block: &mut Value, workdir: &Path) -> Result<(), String> {
    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
    let name = name.to_owned();
    let Some(input) = block.get_mut("input").filter(|i| i.is_object()) else {
        return Ok(());
    };
    let mut target = None;
    for key in ["file_path", "notebook_path", "path"] {
        let Some(path) = input.get(key).and_then(Value::as_str) else {
            continue;
        };
        let Some(full) = inside(workdir, path) else {
            if matches!(name.as_str(), "Write" | "Edit" | "MultiEdit") {
                return Err(format!("{path} is outside the run's folder; not written"));
            }
            continue;
        };
        input[key] = Value::String(full.display().to_string());
        target.get_or_insert(full);
    }
    let Some(file) = target else {
        return Ok(());
    };
    let text = |key: &str, input: &Value| {
        input
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    match name.as_str() {
        "Write" => write(&file, &text("content", input)),
        "Edit" => {
            let all = input.get("replace_all").and_then(Value::as_bool) == Some(true);
            let edit = (text("old_string", input), text("new_string", input), all);
            edit_file(&file, &[edit])
        }
        "MultiEdit" => {
            let edits: Vec<(String, String, bool)> = input
                .get("edits")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|e| {
                    let all = e.get("replace_all").and_then(Value::as_bool) == Some(true);
                    (text("old_string", e), text("new_string", e), all)
                })
                .collect();
            edit_file(&file, &edits)
        }
        _ => Ok(()),
    }
}

/// `path` (relative to the repository, or absolute) as an absolute path inside `workdir`;
/// `None` when it points elsewhere.
fn inside(workdir: &Path, path: &str) -> Option<PathBuf> {
    let relative = relative_to(&workdir.display().to_string(), path);
    let relative = RepoPath::new(relative.replace('\\', "/")).ok()?;
    Some(workdir.join(relative.as_str()))
}

fn write(file: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(file, content).map_err(|e| format!("{}: {e}", file.display()))
}

/// Apply `(old, new, replace_all)` edits in order, all or none, the way Claude Code's Edit
/// does: `old` must be there, and only once unless `replace_all`. A file with CRLF line
/// endings gets CRLF in the new text too.
fn edit_file(file: &Path, edits: &[(String, String, bool)]) -> Result<(), String> {
    let mut text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let crlf = text.contains("\r\n");
    for (old, new, all) in edits {
        let fix = |s: &str| {
            if crlf && !s.contains("\r\n") {
                s.replace('\n', "\r\n")
            } else {
                s.to_owned()
            }
        };
        let (old, new) = (fix(old), fix(new));
        let count = if old.is_empty() {
            0
        } else {
            text.matches(&old).count()
        };
        text = match count {
            0 => return Err("String to replace not found in file.".to_owned()),
            1 => text.replacen(&old, &new, 1),
            _ if *all => text.replace(&old, &new),
            n => {
                return Err(format!(
                    "Found {n} matches of the string to replace, but replace_all is false."
                ));
            }
        };
    }
    write(file, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_run::{Run, follow_run};

    fn command(dir: &Path) -> ClaudeCommand {
        ClaudeCommand {
            program: "fake".to_owned(),
            args: Vec::new(),
            cwd: dir.to_owned(),
        }
    }

    fn tool(id: &str, name: &str, input: Value) -> String {
        serde_json::json!({"type": "assistant", "message": {"id": format!("m-{id}"),
            "model": "fake", "content": [{"type": "tool_use", "id": id, "name": name,
            "input": input}]}})
        .to_string()
    }

    fn result(id: &str) -> String {
        serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result",
            "tool_use_id": id, "content": "ok"}]}})
        .to_string()
    }

    fn play_script(dir: &Path, lines: &[String]) -> (Run, String) {
        let runner = FakeRunner::new(&lines.join("\n"));
        let mut saved = Vec::new();
        let mut process = runner.start(&command(dir)).unwrap();
        while let Some(line) = process.next_line() {
            saved.push(line.unwrap());
        }
        let stream = saved.join("\n");
        (Run::from_stream(&stream), stream)
    }

    #[test]
    fn edits_land_on_disk_and_in_the_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/Order.cs"), "class Order\r\n{\r\n}\r\n").unwrap();
        let lines = [
            r#"{"type":"system","subtype":"init","cwd":"/elsewhere","model":"fake"}"#.to_owned(),
            tool(
                "t1",
                "Read",
                serde_json::json!({"file_path": "src/Order.cs"}),
            ),
            result("t1"),
            tool(
                "t2",
                "Edit",
                serde_json::json!({"file_path": "src/Order.cs",
                "old_string": "{\n}", "new_string": "{\n    int Count;\n}"}),
            ),
            result("t2"),
            tool(
                "t3",
                "Write",
                serde_json::json!({"file_path": "src/New/Line.cs",
                "content": "class Line {}\n"}),
            ),
            result("t3"),
        ];
        let (run, _) = play_script(dir.path(), &lines);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/Order.cs")).unwrap(),
            "class Order\r\n{\r\n    int Count;\r\n}\r\n",
            "CRLF kept"
        );
        assert!(dir.path().join("src/New/Line.cs").is_file());
        assert_eq!(run.files_edited(), ["src/Order.cs", "src/New/Line.cs"]);
        assert_eq!(run.lead().read, ["src/Order.cs"]);
    }

    #[test]
    fn a_failed_edit_is_reported_and_nothing_escapes_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one one\n").unwrap();
        let outside = dir
            .path()
            .parent()
            .unwrap()
            .join("concede-fake-outside.txt");
        let lines = [
            tool(
                "t1",
                "Edit",
                serde_json::json!({"file_path": "a.txt",
                "old_string": "one", "new_string": "two"}),
            ),
            result("t1"),
            tool(
                "t2",
                "Write",
                serde_json::json!({"file_path": "../concede-fake-outside.txt",
                "content": "x"}),
            ),
            result("t2"),
            tool(
                "t3",
                "MultiEdit",
                serde_json::json!({"file_path": "a.txt", "edits": [
                    {"old_string": "one", "new_string": "1", "replace_all": true},
                    {"old_string": "1 1", "new_string": "done"}]}),
            ),
            result("t3"),
        ];
        let (_, stream) = play_script(dir.path(), &lines);
        assert!(stream.contains("Found 2 matches"), "{stream}");
        assert!(stream.contains("outside the run"), "{stream}");
        assert!(!outside.exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "done\n"
        );
    }

    #[test]
    fn a_fake_run_follows_like_a_real_one() {
        let dir = tempfile::tempdir().unwrap();
        let lines = [
            tool(
                "t1",
                "Write",
                serde_json::json!({"file_path": "x.txt", "content": "x"}),
            ),
            r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#.to_owned(),
        ];
        let runner = FakeRunner::new(&lines.join("\n"));
        let run = follow_run(&runner, &command(dir.path()), None, |_, _| {}).unwrap();
        assert!(run.result.is_some());
        assert!(dir.path().join("x.txt").is_file());
    }

    fn target(path: &str, line: u32, kind: &str, short: &str) -> NodeTarget {
        NodeTarget {
            kind: kind.to_owned(),
            name: format!("Shop.{short}"),
            short: short.to_owned(),
            component: Some("Shop".to_owned()),
            location: Some(crate::code_map::Location {
                path: RepoPath::new(path).unwrap(),
                lines: crate::model::LineRange::new(line, line + 2).unwrap(),
            }),
            uses: vec![crate::code_map::Location {
                path: RepoPath::new("Item.cs").unwrap(),
                lines: crate::model::LineRange::new(1, 1).unwrap(),
            }],
        }
    }

    #[test]
    fn the_node_script_marks_the_declaration_in_any_repository() {
        let dir = tempfile::tempdir().unwrap();
        let source = "namespace Shop;\r\n\r\n    // a\r\n    class Order\r\n    {\r\n    }\r\n    class Order2 {}\r\n";
        std::fs::write(dir.path().join("Order.cs"), source).unwrap();
        let runner = FakeRunner::for_node(target("Order.cs", 4, "class", "Order"), "Add a retry");
        let run = follow_run(&runner, &command(dir.path()), None, |_, _| {}).unwrap();
        let marked = source.replace(
            "    class Order\r\n",
            "    class Order // TODO(fake agent): Add a retry\r\n",
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Order.cs")).unwrap(),
            marked,
            "marked on the declaration's line, CRLF kept"
        );
        assert_eq!(run.files_edited(), ["Order.cs"]);
        assert_eq!(
            run.lead().read,
            ["Order.cs", "Item.cs"],
            "and a type it uses"
        );
        assert!(run.result.is_some());
    }

    #[test]
    fn a_marker_grows_until_unique_and_a_project_gets_an_xml_comment() {
        let text = "  {\n  }\n  {\n  x\n";
        let (old, new) = marker_edit("A.cs", text, 3, "do it").unwrap();
        assert_eq!(old, "  {\n  x");
        assert_eq!(new, "  { // TODO(fake agent): do it\n  x");
        assert_eq!(marker_edit("A.cs", "a\na", 2, "x"), None, "never unique");
        assert_eq!(marker_edit("A.cs", "a\n", 9, "x"), None, "past the end");
        let project = "<Project Sdk=\"x\">\n</Project>\n";
        let (old, new) = marker_edit("Shop.csproj", project, 1, "a -- b").unwrap();
        assert_eq!(old, "<Project Sdk=\"x\">");
        assert_eq!(new, "<Project Sdk=\"x\"> <!-- TODO(fake agent): a - b -->");
    }

    #[test]
    fn a_missing_file_changes_nothing() {
        let lines = node_script(&target("Gone.cs", 1, "class", "Gone"), "x", None);
        let run = Run::from_stream(&lines.join(
            "
",
        ));
        assert!(run.files_edited().is_empty());
        assert!(run.result.unwrap().contains("couldn't find"));
    }

    #[test]
    fn the_shipped_eshop_script_is_a_valid_stream() {
        let script = include_str!("../../../../examples/fake-agent/eshop-stock.jsonl");
        for line in script.lines() {
            serde_json::from_str::<Value>(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        }
        let run = Run::from_stream(script);
        assert!(run.result.is_some());
        assert!(!run.files_edited().is_empty());
    }
}
