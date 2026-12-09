// Test helpers outside #[test] functions aren't covered by allow-unwrap-in-tests;
// panicking is the right failure mode for test setup.
#![allow(clippy::unwrap_used)]

//! End-to-end tests: run the real `concede` binary against a throwaway git repository.

use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

const CONCEDE: &str = env!("CARGO_BIN_EXE_concede");

struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Self {
        let repo = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test User"],
            &["config", "user.email", "test@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
        ] {
            repo.git(args);
        }
        repo
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn write(&self, path: &str, content: &str) {
        std::fs::write(self.path().join(path), content).unwrap();
    }

    fn run(&self, args: &[&str], stdin: Option<&str>) -> Output {
        self.run_with(args, stdin, &[])
    }

    fn run_with(&self, args: &[&str], stdin: Option<&str>, env: &[(&str, String)]) -> Output {
        let mut child = Command::new(CONCEDE)
            .args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir(self.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            let mut pipe = child.stdin.take().unwrap();
            pipe.write_all(stdin.unwrap_or("").as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    }

    /// Run and expect success; return stdout.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args, None);
        assert!(
            out.status.success(),
            "concede {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }
}

fn numbered(n: u32) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn capture_log_review_link_and_why() {
    let repo = Repo::new();
    repo.write("Order.cs", &numbered(10));
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "base"]);

    // An agent edits line 3 and the hook reports it, in Claude Code's payload shape.
    repo.write("Order.cs", &numbered(10).replace("line 3\n", "retry()\n"));
    let file = repo.path().join("Order.cs");
    let payload = json!({
        "session_id": "s1",
        "hook_event_name": "PostToolUse",
        "tool_name": "Edit",
        "tool_input": { "file_path": file, "old_string": "line 3\n", "new_string": "retry()\n" },
        "tool_response": { "structuredPatch": [
            { "oldStart": 2, "oldLines": 3, "newStart": 2, "newLines": 3,
              "lines": [" line 2", "-line 3", "+retry()", " line 4"] }
        ]}
    });
    let out = repo.run(&["capture"], Some(&payload.to_string()));
    assert!(out.status.success());

    let inbox = repo.json(&["inbox", "--json"]);
    assert_eq!(inbox["unexplained"].as_array().unwrap().len(), 1);
    assert_eq!(
        inbox["unexplained"][0]["change"]["hunks"][0]["new_start"],
        3
    );

    // The agent explains it; the decision claims the capture.
    let decision = repo.json(&[
        "log",
        "--json",
        "--task",
        "Add retry",
        "--reasoning",
        "Transient failures",
        "--file",
        "Order.cs",
        "--agent",
        "claude-code",
        "--session",
        "s1",
        "--alternative",
        "Polly: new dependency",
    ]);
    let id = decision["id"].as_str().unwrap().to_owned();
    assert_eq!(decision["captures"].as_array().unwrap().len(), 1);
    let inbox = repo.json(&["inbox", "--json"]);
    assert!(inbox["unexplained"].as_array().unwrap().is_empty());
    assert_eq!(inbox["sessions"][0]["session"], "s1");

    // Review by prefix, commit, link.
    assert!(
        repo.ok(&["review", &id[..14], "--approve"])
            .contains("approved")
    );
    repo.git(&["commit", "-qam", "retry"]);
    assert!(repo.ok(&["link"]).contains(&format!("linked {id}")));
    assert!(repo.ok(&["inbox"]).contains("Inbox zero"));

    // Insert two lines at the top: line 3 is now line 5, and why still finds it.
    repo.write(
        "Order.cs",
        &format!("a\nb\n{}", numbered(10).replace("line 3\n", "retry()\n")),
    );
    let why = repo.json(&["why", "Order.cs:5", "--json"]);
    let entry = &why["entries"][0];
    assert_eq!(entry["kind"], "decision");
    assert_eq!(entry["state"]["review"], "approved");
    assert_eq!(
        entry["hunks"][0]["current"],
        json!({ "start": 5, "end": 5 })
    );
    assert_eq!(entry["hunks"][0]["mapping"], "unchanged");
    assert!(
        repo.json(&["why", "Order.cs:3", "--json"])["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let text = repo.ok(&["why", "Order.cs:5"]);
    assert!(
        text.contains("Add retry") && text.contains("5 (was 3)") && text.contains("Polly"),
        "{text}"
    );
}

#[test]
fn stories_group_by_intent_across_sessions() {
    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "base"]);
    repo.write("a.txt", "one\ntwo\n");

    // Two decisions in different sessions share an intent; a third is untagged.
    let log = |task: &str, session: &str, intent: Option<&str>| -> String {
        let mut args = vec![
            "log",
            "--json",
            "--task",
            task,
            "--reasoning",
            "because",
            "--file",
            "a.txt",
            "--agent",
            "claude-code",
            "--session",
            session,
        ];
        if let Some(intent) = intent {
            args.push("--intent");
            args.push(intent);
        }
        repo.json(&args)["id"].as_str().unwrap().to_owned()
    };
    let first = log("A", "s1", Some("order-validation"));
    log("B", "s2", Some("order-validation"));
    log("C", "s1", None);

    let stories = repo.json(&["stories", "--json"]);
    let all = stories["stories"].as_array().unwrap();

    // The shared intent collapses the two sessions into one story.
    let intent = all.iter().find(|s| s["kind"] == "intent").unwrap();
    assert_eq!(intent["key"], "order-validation");
    assert_eq!(intent["decisions"].as_array().unwrap().len(), 2);
    assert_eq!(intent["status"], "unreviewed");
    assert_eq!(intent["files"], json!(["a.txt"]));

    // The untagged decision falls back to its session.
    let session = all.iter().find(|s| s["kind"] == "session").unwrap();
    assert_eq!(session["key"], "s1");
    assert_eq!(session["decisions"].as_array().unwrap().len(), 1);

    // Approving one decision in the intent story makes it mixed.
    repo.ok(&["review", &first, "--approve"]);
    let stories = repo.json(&["stories", "--json"]);
    let intent = stories["stories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "intent")
        .unwrap()
        .clone();
    assert_eq!(intent["status"], "mixed");
    assert_eq!(intent["review"]["approved"], 1);
    assert_eq!(intent["review"]["unreviewed"], 1);

    // Text output names the story.
    assert!(
        repo.ok(&["stories"]).contains("Intent: order-validation"),
        "text output should name the intent story"
    );
}

#[test]
fn capture_never_fails_the_agent() {
    let repo = Repo::new();
    for payload in [
        "not json",
        r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#,
        "",
    ] {
        let out = repo.run(&["capture"], Some(payload));
        assert!(out.status.success(), "payload {payload:?}");
    }
    // An unexpected argument (say, from a newer hook config) doesn't turn into clap's
    // exit code 2, which Claude Code treats as blocking.
    for args in [
        &["capture", "--no-such-flag"][..],
        &["--repo", ".", "capture", "extra"][..],
    ] {
        let out = repo.run(args, Some("{}"));
        assert!(out.status.success(), "args {args:?}");
    }
    // Other commands still reject bad arguments.
    assert!(!repo.run(&["log", "--no-such-flag"], None).status.success());
    // A file outside any repository is ignored quietly.
    let elsewhere = tempfile::tempdir().unwrap();
    let payload = json!({ "tool_name": "Write", "tool_input": { "file_path": elsewhere.path().join("x.txt") } });
    assert!(
        repo.run(&["capture"], Some(&payload.to_string()))
            .status
            .success()
    );
}

#[test]
fn capture_records_reads_out_of_git() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    repo.write("src/A.cs", "class A {}\n");
    repo.write("src/B.cs", "class B { A a; }\n");
    let read = json!({ "session_id": "s-1", "cwd": repo.path(), "tool_name": "Read",
        "tool_input": { "file_path": repo.path().join("src/A.cs") },
        "tool_response": { "type": "text", "file": { "startLine": 1, "numLines": 1, "totalLines": 1 } } });
    let grep = json!({ "session_id": "s-1", "cwd": repo.path(), "tool_name": "Grep",
        "tool_input": { "pattern": "A", "output_mode": "files_with_matches" },
        "tool_response": { "mode": "files_with_matches", "filenames": ["src/B.cs", "src/Gone.cs"] } });
    for payload in [read, grep] {
        let out = repo.run(&["capture"], Some(&payload.to_string()));
        assert!(out.status.success());
    }
    let text = std::fs::read_to_string(repo.path().join(".concede/reads/s-1.jsonl")).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[0]["path"], "src/A.cs");
    assert_eq!(lines[0]["kind"], "opened");
    assert!(lines[0].get("lines").is_none(), "the whole file");
    assert_eq!(lines[1]["path"], "src/B.cs");
    assert_eq!(lines[1]["kind"], "searched");
    let ignore = std::fs::read_to_string(repo.path().join(".concede/.gitignore")).unwrap();
    assert!(ignore.lines().any(|l| l == "reads/"), "{ignore}");
    // A read is not an edit: no capture.
    assert!(!repo.path().join(".concede/captures").exists());
}

#[test]
fn log_reads_json_from_stdin_and_reports_bad_input() {
    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    let input =
        json!({ "task": "Seed", "reasoning": "Needed a file", "files": [{ "path": "a.txt" }] });
    let out = repo.run(&["log", "--stdin", "--json"], Some(&input.to_string()));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let decision: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(decision["source"], "human");
    assert_eq!(decision["changes"][0]["hunks"][0]["new_lines"], 1);

    let bad = repo.run(&["log", "--stdin"], Some(r#"{"task": "x"}"#));
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("invalid decision JSON"));

    let missing = repo.run(&["review", "ZZZZZZZZ", "--approve"], None);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no decision or capture matches"));
}

/// Drive `concede mcp` over stdio with JSON-RPC, the way Claude Code does.
#[test]
fn mcp_server_records_decisions_with_the_session_from_the_environment() {
    use std::io::{BufRead, BufReader, Write};

    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "base"]);
    repo.write("a.txt", "one\ntwo\n");

    let mut child = Command::new(CONCEDE)
        .arg("mcp")
        .current_dir(repo.path())
        .env("CLAUDE_CODE_SESSION_ID", "mcp-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |message: Value| -> Option<Value> {
        writeln!(stdin, "{message}").unwrap();
        message.get("id")?;
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        Some(serde_json::from_str(&line).unwrap())
    };

    let init = call(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "test", "version": "0"}}}),
    )
    .unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "concede");
    call(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = call(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["record_decision", "why"]);

    let result = call(
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "record_decision", "arguments": {
            "task": "Add a second line", "reasoning": "Needed for the test",
            "files": [{"path": "a.txt"}], "model": "test-model"}}}),
    )
    .unwrap();
    let text = result["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Recorded decision"), "{result}");
    assert!(text.contains("a.txt: lines 2"), "{text}");

    let bad = call(
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
        "name": "why", "arguments": {"path": "a.txt", "lines": "zero"}}}),
    )
    .unwrap();
    assert_eq!(bad["result"]["isError"], true);

    drop(stdin);
    assert!(child.wait().unwrap().success());

    let inbox = repo.json(&["inbox", "--json"]);
    let decision = &inbox["sessions"][0]["decisions"][0];
    assert_eq!(inbox["sessions"][0]["session"], "mcp-session");
    assert_eq!(decision["agent"]["model"], "test-model");
    assert_eq!(decision["source"], "agent");
}

/// A stand-in `claude` on PATH that runs `script` (sh) in the run's folder.
#[cfg(unix)]
fn fake_claude(script: &str) -> (tempfile::TempDir, String) {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let path = bin.path().join("claude");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let search = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    (bin, search)
}

#[cfg(unix)]
const RESULT_LINE: &str =
    r#"echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'"#;

#[cfg(unix)]
fn worktrees(repo: &Repo) -> Vec<String> {
    std::fs::read_dir(repo.path().join(".concede/worktrees"))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
#[test]
fn a_run_never_throws_away_work() {
    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "base"]);

    // Files made by a command, not the edit tools, are committed on the run's branch.
    let (_bin, path) = fake_claude(&format!("echo made > made-by-bash.txt\n{RESULT_LINE}"));
    let out = repo.run_with(&["run", "make a file"], None, &[("PATH", path)]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("made by commands"), "{stdout}");
    let branch = Command::new("git")
        .arg("-C")
        .arg(repo.path())
        .args([
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/concede",
        ])
        .output()
        .unwrap();
    let branch = String::from_utf8(branch.stdout).unwrap().trim().to_owned();
    let shown = Command::new("git")
        .arg("-C")
        .arg(repo.path())
        .args(["show", &format!("{branch}:made-by-bash.txt")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&shown.stdout), "made\n");
    assert_eq!(
        worktrees(&repo).len(),
        1,
        "a run with work keeps its worktree"
    );

    // Prune keeps it: its branch has work.
    let pruned = repo.ok(&["run", "--prune"]);
    assert!(pruned.contains("Removed 0, kept 1"), "{pruned}");

    // A run that does nothing leaves nothing behind.
    let (_bin, path) = fake_claude(RESULT_LINE);
    let out = repo.run_with(&["run", "do nothing"], None, &[("PATH", path)]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(worktrees(&repo).len(), 1);

    // claude failing before it finishes: the empty worktree is cleaned up, the error shown.
    let (_bin, path) = fake_claude("echo boom >&2\nexit 3");
    let out = repo.run_with(&["run", "fail early"], None, &[("PATH", path)]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("boom"));
    assert_eq!(worktrees(&repo).len(), 1);
}
