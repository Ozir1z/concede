use std::path::Path;
use std::time::Duration;

use crate::agent_team::ClaudeCommand;
use crate::change_store::ChangeStore;
use crate::git::GitCli;
use crate::model::RepoPath;

use super::process::find_program;
use super::stream::{first_line, relative_to};

#[test]
fn a_runs_file_comes_from_its_worktree_then_its_branch() {
    use crate::git::tests::TestRepo;
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    let base = repo.commit_all("base");
    let wt = repo.path().join(".concede/worktrees/r1");
    repo.store()
        .add_worktree(&wt, "concede/r1")
        .expect("worktree");
    std::fs::write(wt.join("a.txt"), "one\n2\n").expect("edit");
    let mut header = RunHeader::new("t", "pair", Some("concede/r1"));
    header.base = Some(base.to_string());
    let init = serde_json::json!({"type": "system", "subtype": "init", "cwd": wt});
    let run = Run::from_stream(&format!("{}\n{init}\n", header.to_line()));
    let a = RepoPath::new("a.txt").expect("path");

    let live = run_file(repo.path(), &run, &a).expect("from the worktree");
    assert_eq!(live.from, RunFileSource::Worktree);
    assert_eq!(live.text, "one\n2\n");
    assert_eq!(
        live.hunks.len(),
        1,
        "uncommitted edits show while the run is live"
    );
    assert_eq!(live.hunks[0].removed, ["two"]);
    let edit = serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "model": "claude-haiku-5-5", "content": [{"type": "tool_use", "id": "t1",
        "name": "Edit", "input": {"file_path": wt.join("a.txt")}}]}});
    let edited_run = Run::from_stream(&format!("{}\n{init}\n{edit}\n", header.to_line()));
    assert_eq!(edited_run.files_edited(), ["a.txt"]);
    assert_eq!(
        run_line_counts(repo.path(), &edited_run).expect("counts"),
        [("a.txt".to_owned(), 1, 1)]
    );

    // Finished: committed on its branch, worktree removed (branch kept).
    let wt_repo = GitCli::open(&wt).expect("open");
    wt_repo.commit_changes("run", &[]).expect("commit");
    repo.git(&["worktree", "remove", "--force", wt.to_str().expect("utf-8")]);
    let done = run_file(repo.path(), &run, &a).expect("from the branch");
    assert_eq!(done.from, RunFileSource::Branch("concede/r1".into()));
    assert_eq!(done.text, "one\n2\n");
    assert_eq!(done.hunks[0].removed, ["two"]);
    assert_eq!(
        run_line_counts(repo.path(), &edited_run).expect("counts"),
        [("a.txt".to_owned(), 1, 1)],
        "the same counts from the branch"
    );

    repo.git(&["branch", "-D", "concede/r1"]);
    let gone = run_file(repo.path(), &run, &a).expect_err("nothing left");
    assert!(gone.contains("gone"), "{gone}");
}

#[test]
fn decision_log_files_are_recognised() {
    let is = |p: &str| super::is_decision_log_file(&RepoPath::new(p).expect("path"));
    assert!(is(".concede/decisions/01M93X7BBYZXFES9WRRJ0AJQNJ.json"));
    assert!(is(".concede/captures/01M93X75NARHF64VNEXZJV6GMW.json"));
    assert!(!is(".concede/runs/x.jsonl"));
    assert!(!is(".concede/capture-errors.log"));
    assert!(!is("src/.concede/decisions/a.json"));
    assert!(!is("bin/Debug/app.json"));
}

use super::*;

const PROBE: &str = include_str!("../../tests/fixtures/claude-code/team-run.jsonl");

fn by_role<'a>(run: &'a Run, role: &str) -> &'a AgentState {
    run.agents
        .iter()
        .find(|a| a.role == role)
        .unwrap_or_else(|| panic!("no {role}"))
}

#[test]
fn the_probe_run_has_a_lead_and_two_sub_agents() {
    let run = Run::from_stream(PROBE);
    assert_eq!(run.cwd.as_deref(), Some("/work/acme"));
    assert_eq!(run.agents.len(), 3);
    assert_eq!(run.lead().model.as_deref(), Some("claude-haiku-5-5"));
    let coder = by_role(&run, "coder");
    let tester = by_role(&run, "tester");
    assert_eq!(coder.model.as_deref(), Some("claude-sonnet-5-5"));
    assert_eq!(tester.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(coder.parent, Some(0));
    assert_eq!(coder.depth(&run), 1);
    assert_eq!(coder.task, "Add is_even to calc.py");
}

#[test]
fn files_are_relative_and_split_into_read_and_edited() {
    let run = Run::from_stream(PROBE);
    let coder = by_role(&run, "coder");
    assert_eq!(coder.read, ["calc.py"]);
    assert_eq!(coder.edited, ["calc.py"]);
    assert_eq!(by_role(&run, "tester").edited, ["test_calc.py"]);
    assert_eq!(run.files_edited(), ["calc.py", "test_calc.py"]);
}

#[test]
fn sub_agents_finish_with_usage_and_a_summary() {
    let run = Run::from_stream(PROBE);
    assert_eq!(run.running(), 0);
    let coder = by_role(&run, "coder");
    assert_eq!(coder.status, AgentStatus::Done);
    assert_eq!(coder.tokens, Some(7002));
    assert_eq!(coder.duration_ms, Some(4172));
    assert_eq!(coder.tool_uses, 2);
    assert!(
        coder
            .summary
            .as_deref()
            .is_some_and(|s| s.contains("is_even"))
    );
    assert_eq!(coder.activity, None, "a finished agent is doing nothing");
}

#[test]
fn a_denied_tool_is_charged_to_the_agent_that_asked() {
    let run = Run::from_stream(PROBE);
    let denied = &by_role(&run, "tester").denied;
    assert_eq!(denied.len(), 1);
    assert!(denied[0].starts_with("$ python3 -m unittest"), "{denied:?}");
    assert!(run.lead().denied.is_empty());
}

#[test]
fn each_agent_keeps_its_steps_in_order() {
    let run = Run::from_stream(PROBE);
    let coder = by_role(&run, "coder");
    let tools: Vec<&str> = coder
        .steps
        .iter()
        .filter(|s| s.kind == StepKind::Tool)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(tools.first(), Some(&"Read calc.py"), "{tools:?}");
    assert!(tools.contains(&"Edit calc.py"), "{tools:?}");
    let tester = by_role(&run, "tester");
    let refused: Vec<_> = tester
        .steps
        .iter()
        .filter(|s| s.kind == StepKind::Denied)
        .collect();
    assert_eq!(refused.len(), 1);
    assert!(
        !tester
            .steps
            .iter()
            .any(|s| s.kind == StepKind::Tool && s.text == refused[0].text),
        "a refused call shows once, as refused"
    );
}

#[test]
fn the_last_result_and_cost_per_model_win() {
    let run = Run::from_stream(PROBE);
    assert!(!run.is_error);
    assert!(
        run.result
            .as_deref()
            .is_some_and(|r| r.contains("5 tests pass"))
    );
    let cost = run.cost_usd.expect("cost");
    assert!(cost > 0.02 && cost < 0.04, "{cost}");
    assert_eq!(run.model_costs.len(), 2);
    let sum: f64 = run.model_costs.iter().map(|m| m.cost_usd).sum();
    assert!((sum - cost).abs() < 1e-9);
}

#[test]
fn events_come_in_order_for_a_live_view() {
    let mut run = Run::new();
    let events: Vec<RunEvent> = PROBE.lines().flat_map(|l| run.apply_line(l)).collect();
    assert!(matches!(events[0], RunEvent::Started { .. }));
    let started: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            RunEvent::AgentStarted { agent } => Some(run.agents[*agent].role.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(started, ["coder", "tester"], "each start reported once");
    let finished = events
        .iter()
        .filter(|e| matches!(e, RunEvent::AgentFinished { .. }))
        .count();
    assert_eq!(finished, 2);
    let results = events
        .iter()
        .filter(|e| matches!(e, RunEvent::Result { .. }))
        .count();
    assert_eq!(results, 3, "one per lead turn");
    assert!(events.iter().any(|e| matches!(
        e,
        RunEvent::Tool { activity, .. } if activity == "Edit calc.py"
    )));
}

#[test]
fn peaks_count_sub_agents_running_at_once() {
    let run = Run::from_stream(PROBE);
    assert_eq!(
        run.peak_running, 1,
        "the tester started after the coder finished"
    );
    assert_eq!(run.peak_of("coder"), 1);
    let mut run = Run::new();
    for id in ["a", "b"] {
        run.apply_line(&format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Agent","input":{{"subagent_type":"coder"}}}}]}}}}"#));
    }
    assert_eq!(run.peak_running, 2);
    assert_eq!(run.peak_of("coder"), 2);
    assert_eq!(run.peak_of("tester"), 0);
}

#[test]
fn run_ids_are_sortable_and_readable() {
    let id = run_id("Add is_even() to calc.py, please!", "20261204-231500");
    assert_eq!(id, "20261204-231500-add-is-even-to-calc-py");
    assert_eq!(run_id("   ", "t"), "t-run");
    assert_eq!(run_id("Héllo wörld", "t"), "t-h-llo-w-rld");
    assert_eq!(run_slug(&id), "add-is-even-to-calc-py");
}

#[test]
fn run_paths_live_under_the_data_dir() {
    let paths = RunPaths::new(Path::new("/r"), "20261204-1-x");
    assert_eq!(
        paths.stream,
        Path::new("/r/.concede/runs/20261204-1-x.jsonl")
    );
    assert_eq!(
        paths.worktree,
        Path::new("/r/.concede/worktrees/20261204-1-x")
    );
    assert_eq!(paths.branch, "concede/20261204-1-x");
}

#[test]
fn the_header_line_carries_the_task() {
    let header = RunHeader::new("Add is_even", "pair: coder, reviewer", Some("concede/x"));
    let mut run = Run::new();
    assert!(run.apply_line(&header.to_line()).is_empty());
    assert_eq!(run.header, Some(header));
    assert_eq!(run.agents.len(), 1);
}

#[test]
fn the_committed_marker_records_the_commit_and_keeps_the_header() {
    let header = RunHeader::new("Add is_even", "pair: coder, reviewer", Some("concede/x"));
    let mut run = Run::new();
    run.apply_line(&header.to_line());
    // Concede appends this after the agents stop and it commits their work.
    let events = run.apply_line(&committed_line("abc1234"));
    assert!(events.is_empty(), "the marker isn't an agent step");
    assert_eq!(run.committed.as_deref(), Some("abc1234"));
    // It shares the "concede" type with the header but must not overwrite it.
    assert_eq!(run.header, Some(header));
}

#[test]
fn synthetic_messages_dont_replace_the_model() {
    let mut run = Run::new();
    run.apply_line(r#"{"type":"assistant","message":{"model":"claude-haiku-5-5","content":[]}}"#);
    run.apply_line(r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error"}]}}"#);
    assert_eq!(run.lead().model.as_deref(), Some("claude-haiku-5-5"));
}

#[test]
fn repeated_message_events_count_a_tool_call_once() {
    let line = r#"{"type":"assistant","message":{"model":"m","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/x/a.rs"}}]}}"#;
    let mut run = Run::new();
    run.apply_line(line);
    run.apply_line(line);
    assert_eq!(run.lead().tool_uses, 1);
}

#[test]
fn a_foreground_sub_agent_ends_with_its_tool_result() {
    let mut run = Run::new();
    run.apply_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a1","name":"Task","input":{"subagent_type":"coder","description":"do it"}}]}}"#);
    assert_eq!(run.running(), 1);
    let events = run.apply_line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a1","content":[{"type":"text","text":"Done: changed a.rs"}]}]}}"#);
    assert_eq!(events, [RunEvent::AgentFinished { agent: 1 }]);
    assert_eq!(run.agents[1].summary.as_deref(), Some("Done: changed a.rs"));
}

#[test]
fn nested_sub_agents_hang_under_their_parent() {
    let mut run = Run::new();
    run.apply_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a1","name":"Agent","input":{"subagent_type":"coder"}}]}}"#);
    run.apply_line(r#"{"type":"assistant","parent_tool_use_id":"a1","message":{"content":[{"type":"tool_use","id":"a2","name":"Agent","input":{"subagent_type":"Explore"}}]}}"#);
    let explore = by_role(&run, "Explore");
    assert_eq!(explore.parent, Some(1));
    assert_eq!(explore.depth(&run), 2);
}

#[test]
fn junk_and_unknown_events_are_skipped() {
    let mut run = Run::new();
    assert!(run.apply_line("not json").is_empty());
    assert!(
        run.apply_line(r#"{"type":"something_new","x":1}"#)
            .is_empty()
    );
    assert!(run.apply_line("").is_empty());
    assert_eq!(run.stray_lines, 1);
}

#[test]
fn an_error_result_is_an_error() {
    let mut run = Run::new();
    run.apply_line(r#"{"type":"result","subtype":"error_max_turns","is_error":false,"result":""}"#);
    assert!(run.is_error);
}

#[test]
fn memory_files_above_a_nested_worktree_are_duplicates() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path();
    let wt = root.join(".concede/worktrees/run");
    std::fs::create_dir_all(wt.join(".claude")).expect("mkdir");
    std::fs::create_dir_all(root.join(".claude")).expect("mkdir");
    for f in ["CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"] {
        std::fs::write(root.join(f), "x").expect("write");
    }
    std::fs::write(wt.join("CLAUDE.md"), "x").expect("write");
    assert_eq!(
        duplicate_memory(root, &wt),
        [root.join("CLAUDE.md"), root.join(".claude/CLAUDE.md")]
    );
    assert!(duplicate_memory(root, root).is_empty());
    assert!(
        duplicate_memory(&wt, root).is_empty(),
        "not inside the repo"
    );
}

#[test]
fn a_run_is_finished_after_the_last_result_with_nothing_running() {
    assert!(Run::from_stream(PROBE).finished());
    let mut run = Run::new();
    run.apply_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a1","name":"Agent","input":{"subagent_type":"coder"}}]}}"#);
    run.apply_line(r#"{"type":"result","subtype":"success","result":"waiting"}"#);
    assert!(!run.finished(), "the coder still runs");
}

#[test]
fn a_tail_reads_only_what_was_added_even_mid_line() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("run.jsonl");
    let lines: Vec<&str> = PROBE.lines().collect();
    let first = format!("{}\n{}", lines[..10].join("\n"), &lines[10][..20]);
    std::fs::write(&path, &first).expect("write");
    let mut tail = RunTail::new(&path);
    assert!(tail.poll().expect("poll"));
    assert!(!tail.poll().expect("poll"), "nothing new");
    let mut rest = lines[10][20..].to_owned();
    rest.push('\n');
    rest.push_str(&lines[11..].join("\n"));
    rest.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("open");
    std::io::Write::write_all(&mut file, rest.as_bytes()).expect("append");
    assert!(tail.poll().expect("poll"));
    assert_eq!(tail.run, Run::from_stream(PROBE));
}

#[test]
fn the_latest_run_is_the_newest_file() {
    let dir = tempfile::tempdir().expect("dir");
    assert_eq!(latest_run(dir.path()), None);
    let runs = dir.path().join(".concede/runs");
    std::fs::create_dir_all(&runs).expect("mkdir");
    std::fs::write(runs.join("a.jsonl"), "").expect("write");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(runs.join("b.jsonl"), "").expect("write");
    std::fs::write(runs.join(".gitignore"), "*").expect("write");
    assert_eq!(latest_run(dir.path()), Some(runs.join("b.jsonl")));
}

#[test]
fn chained_commands_get_a_hint() {
    assert!(denial_hint("$ python3 -m unittest; echo done").is_some());
    assert!(denial_hint("$ cargo test | tail").is_some());
    assert_eq!(denial_hint("$ make deploy"), None);
    assert_eq!(denial_hint("WebFetch"), None);
}

#[test]
fn long_commands_are_shortened() {
    assert_eq!(first_line("cargo test"), "cargo test");
    assert_eq!(first_line("a\nb"), "a…");
    assert_eq!(first_line(&"x".repeat(150)).chars().count(), 101);
}

#[test]
fn replay_runner_gives_back_the_stream() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("run.jsonl");
    std::fs::write(&path, PROBE).expect("write");
    let command = ClaudeCommand {
        program: "claude".into(),
        args: Vec::new(),
        cwd: dir.path().to_owned(),
    };
    let mut process = ReplayRunner::new(&path).start(&command).expect("start");
    let mut run = Run::new();
    while let Some(line) = process.next_line() {
        run.apply_line(&line.expect("line"));
    }
    assert!(process.finish().expect("exit").success);
    assert_eq!(run.agents.len(), 3);
}

#[test]
fn a_missing_program_says_how_to_get_it() {
    let command = ClaudeCommand {
        program: "concede-no-such-program".into(),
        args: Vec::new(),
        cwd: std::env::temp_dir(),
    };
    let error = ClaudeRunner.start(&command).err().expect("fails");
    assert!(error.to_string().contains("install Claude Code"));
}

#[test]
fn paths_become_relative_with_either_separator() {
    assert_eq!(relative_to("/r/app", "/r/app/src/a.cs"), "src/a.cs");
    assert_eq!(relative_to("/r/app/", "/r/app/src/a.cs"), "src/a.cs");
    assert_eq!(relative_to("/r/app", "/r/other/a.cs"), "/r/other/a.cs");
    assert_eq!(
        relative_to("/r/app", "/r/application/a.cs"),
        "/r/application/a.cs"
    );
    assert_eq!(
        relative_to("/r/App", "/r/app/a.cs"),
        "/r/app/a.cs",
        "case counts on Unix"
    );
    assert_eq!(
        relative_to(r"C:\dev\app", r"C:\dev\app\src\Orders\A.cs"),
        "src/Orders/A.cs"
    );
    assert_eq!(relative_to(r"c:\Dev\App", r"C:\dev\app\A.cs"), "A.cs");
    assert_eq!(relative_to("C:/dev/app", r"C:\dev\app\A.cs"), "A.cs");
    assert_eq!(
        relative_to(r"C:\dev\app", r"D:\dev\app\A.cs"),
        r"D:\dev\app\A.cs"
    );
}

#[test]
fn a_tail_keeps_a_character_split_across_polls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.jsonl");
    let line = r#"{"type":"concede","task":"Add → é","team":"solo"}"#.to_owned() + "\n";
    let bytes = line.as_bytes();
    let cut = line.find('→').unwrap() + 1; // inside the arrow's three bytes
    std::fs::write(&path, &bytes[..cut]).unwrap();
    let mut tail = RunTail::new(&path);
    tail.poll().unwrap();
    assert!(tail.run.header.is_none(), "half a line isn't read yet");
    std::fs::write(&path, bytes).unwrap();
    tail.poll().unwrap();
    assert_eq!(
        tail.run.header.as_ref().map(|h| h.task.as_str()),
        Some("Add → é")
    );
}

#[test]
fn programs_are_found_by_extension_in_path_order() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(b.path().join("claude.cmd"), "").unwrap();
    let dirs = || [a.path().to_owned(), b.path().to_owned()];
    let found = find_program("claude", dirs(), &["exe", "cmd"]);
    assert_eq!(found, Some(b.path().join("claude.cmd")));
    std::fs::write(a.path().join("claude.exe"), "").unwrap();
    let found = find_program("claude", dirs(), &["exe", "cmd"]);
    assert_eq!(found, Some(a.path().join("claude.exe")));
    assert_eq!(find_program("nope", dirs(), &["exe"]), None);
}
