//! `concede run`: start an agent, or an optional team of sub-agents, and show live who is
//! doing what (ADR 0027). The rules live in `concede_core::{agent_team, agent_run}`; this
//! file is argument handling and printing.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Local;
use concede_core::agent_team::{STARTER_CONFIG, TEAM_CONFIG};
use concede_core::{
    AgentRunner, AgentStatus, ChangeStore, ClaudeRunner, CommitId, Concede, GitCli, ReplayRunner,
    Run, RunEvent, RunHeader, RunPaths, Team, TeamFile, TeamOverrides, WorktreeCleanup,
    committed_line, duplicate_memory, is_decision_log_file, run_id, run_slug,
};

use crate::args::RunArgs;

pub fn run(concede: &Concede<GitCli>, args: RunArgs) -> Result<()> {
    let root = concede.vcs().root().to_owned();
    if args.init {
        return init(&root);
    }
    if args.prune {
        return prune(concede, &root);
    }
    let style = Style::detect();
    let file = TeamFile::load(&root)?;
    let mut team = file.resolve(&TeamOverrides {
        team: args.team.clone(),
        model: args.model.clone(),
    })?;

    if let Some(replay) = &args.replay {
        let mut runner = ReplayRunner::new(replay);
        runner.delay = Duration::from_millis(args.pace);
        println!("{}", style.bold(&format!("Replaying {}", replay.display())));
        let command = team.command("", &root, &[]);
        let run = follow(&runner, &command, None, &team, &style)?;
        print_summary(&run, &team, &style, None);
        return Ok(());
    }

    let Some(task) = args.task.as_deref().filter(|t| !t.trim().is_empty()) else {
        bail!("say what to do, e.g. concede run \"Add a retry to OrderService.Submit\"");
    };
    let id = run_id(task, &Local::now().format("%Y%m%d-%H%M%S").to_string());
    let paths = RunPaths::new(&root, &id);
    // One intent for the whole run, so its decisions read as one story (ADR 0028).
    team.intent = Some(run_slug(&id).to_owned());
    let workdir = if args.here {
        root.clone()
    } else {
        paths.worktree.clone()
    };
    let command = team.command(task, &workdir, &duplicate_memory(&root, &workdir));

    if args.dry_run {
        println!("team:    {}", team.summary());
        println!(
            "runs in: {}",
            where_label(&root, &workdir, &paths, args.here)
        );
        let mut short = command.clone();
        for arg in short.args.iter_mut() {
            if team.agents_json().as_deref() == Some(arg.as_str()) {
                *arg = "<agents JSON, below>".to_owned();
            } else if team.lead_instructions().as_deref() == Some(arg.as_str()) {
                *arg = "<lead instructions, below>".to_owned();
            }
        }
        println!("command: {}", short.display());
        if let Some(json) = team.agents_json() {
            println!("\n--agents\n{}", pretty_json(&json));
        }
        if let Some(lead) = team.lead_instructions() {
            println!("\n--append-system-prompt\n{lead}");
        }
        return Ok(());
    }

    paths.prepare().context("can't create .concede/runs")?;
    // The commit the run starts from: a worktree is checked out from it, and cleanup only
    // removes a worktree whose branch still points at it.
    let base = concede.vcs().head()?;
    if !args.here {
        if concede.vcs().has_uncommitted_changes()? {
            eprintln!(
                "{}",
                style.warn(
                    "note: you have uncommitted changes; the run starts from the last commit \
                     and won't see them (use --here to run in this checkout)"
                )
            );
        }
        concede
            .vcs()
            .add_worktree(&paths.worktree, &paths.branch)
            .context("couldn't create the run's worktree")?;
    }
    println!(
        "{} {}",
        style.bold("▶ Run"),
        style.dim(&format!(
            "· {} · {}",
            team.summary(),
            where_label(&root, &workdir, &paths, args.here)
        ))
    );
    let started = (|| -> Result<Run> {
        let mut save = File::create(&paths.stream)
            .with_context(|| format!("can't write {}", paths.stream.display()))?;
        let branch = (!args.here).then_some(paths.branch.as_str());
        let mut header = RunHeader::new(task, &team.summary(), branch);
        header.base = base.as_ref().map(|c| c.to_string());
        writeln!(save, "{}", header.to_line())?;
        follow(&ClaudeRunner, &command, Some(save), &team, &style)
    })();
    let run = match started {
        Ok(run) => run,
        Err(error) => {
            // `claude` missing, or it stopped early: don't leave an empty worktree behind.
            if !args.here {
                tidy(concede, &paths, base.as_ref(), &root, &style);
            }
            return Err(error);
        }
    };
    // The run's branch is its own: commit what it left, so `git diff` and `git merge` work.
    let committed = if args.here {
        None
    } else {
        let message = format!(
            "concede run: {}\n\nTeam: {}\nRun: {id}",
            shorten(task.lines().next().unwrap_or(task), 72),
            team.summary()
        );
        let edited = run.files_edited();
        let commit = GitCli::open(&paths.worktree).and_then(|git| {
            // Every new file that isn't ignored is the run's: the worktree started clean.
            // That includes the decision log and files made by commands (`dotnet new`),
            // which the edit tools never saw.
            let new_files = git.untracked()?;
            let by_commands = new_files
                .iter()
                .filter(|f| !is_decision_log_file(f) && !edited.iter().any(|e| e == f.as_str()))
                .count();
            let commit = git.commit_changes(&message, &new_files)?;
            Ok((commit, by_commands))
        });
        match commit {
            Ok((commit, by_commands)) => {
                // Tell a live viewer the work is now committed: the agents' stream stopped
                // growing when they finished, so without this line the app would re-read the
                // still-uncommitted worktree once and call the work uncommitted forever.
                if let Some(id) = &commit
                    && let Ok(mut stream) =
                        std::fs::OpenOptions::new().append(true).open(&paths.stream)
                {
                    let _ = writeln!(stream, "{}", committed_line(id.as_str()));
                }
                if commit.is_some() && by_commands > 0 {
                    println!(
                        "{}",
                        style.dim(&format!(
                            "  committed {by_commands} new file{} made by commands rather than \
                             the edit tools; check {} before merging",
                            if by_commands == 1 { "" } else { "s" },
                            if by_commands == 1 { "it" } else { "them" }
                        ))
                    );
                }
                commit.map(|c| c.as_str()[..7].to_owned())
            }
            Err(error) => {
                eprintln!(
                    "{}",
                    style.warn(&format!(
                        "couldn't commit the run's changes ({error}); they are uncommitted in {}",
                        relative(&root, &paths.worktree)
                    ))
                );
                None
            }
        }
    };
    // A run that changed nothing leaves nothing behind; one with work keeps it.
    let cleaned =
        !args.here && committed.is_none() && tidy(concede, &paths, base.as_ref(), &root, &style);
    let live = Live {
        root: &root,
        paths: &paths,
        here: args.here,
        committed: committed.clone(),
        cleaned,
    };
    print_summary(&run, &team, &style, Some(live));
    if run.is_error {
        bail!("the run ended with an error");
    }
    Ok(())
}

/// Remove the run's worktree and branch if they carry no work, else say what was kept and
/// why. True when removed.
fn tidy(
    concede: &Concede<GitCli>,
    paths: &RunPaths,
    base: Option<&CommitId>,
    root: &Path,
    style: &Style,
) -> bool {
    let place = relative(root, &paths.worktree);
    let Some(base) = base else {
        return false; // a repository without commits: nothing to compare with, keep it
    };
    match concede
        .vcs()
        .remove_empty_worktree(&paths.worktree, &paths.branch, base)
    {
        Ok(WorktreeCleanup::Removed) => true,
        Ok(WorktreeCleanup::HasChanges) => {
            eprintln!(
                "{}",
                style.warn(&format!("kept {place}: it has uncommitted changes"))
            );
            false
        }
        Ok(WorktreeCleanup::HasCommits) => {
            println!(
                "{}",
                style.dim(&format!(
                    "  kept branch {}: the agents committed to it themselves",
                    paths.branch
                ))
            );
            false
        }
        Err(error) => {
            eprintln!(
                "{}",
                style.warn(&format!("couldn't remove {place}: {error}"))
            );
            false
        }
    }
}

/// `concede run --prune`: remove the worktrees and branches of finished runs that carry no
/// work, and list the ones kept. A run whose stream changed in the last minutes may still be
/// going, so it is left alone.
fn prune(concede: &Concede<GitCli>, root: &Path) -> Result<()> {
    let style = Style::detect();
    let worktrees = root.join(concede_core::DATA_DIR).join("worktrees");
    let Ok(entries) = std::fs::read_dir(&worktrees) else {
        println!("No run worktrees.");
        return Ok(());
    };
    let mut ids: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    ids.sort();
    let (mut removed, mut kept) = (0, 0);
    for id in ids {
        let paths = RunPaths::new(root, &id);
        let recent = std::fs::metadata(&paths.stream)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < Duration::from_secs(300)));
        let mut run = Run::new();
        for line in std::fs::read_to_string(&paths.stream)
            .unwrap_or_default()
            .lines()
        {
            run.apply_line(line);
        }
        if run.result.is_none() && recent {
            println!("  {} {id}: may still be running", style.dim("skip"));
            kept += 1;
            continue;
        }
        let base = run
            .header
            .as_ref()
            .and_then(|h| h.base.as_deref())
            .and_then(|b| CommitId::new(b).ok());
        if base.is_none() {
            println!("  {} {id}: its start commit is unknown", style.dim("keep"));
            kept += 1;
            continue;
        }
        if tidy(concede, &paths, base.as_ref(), root, &style) {
            println!("  removed {id}");
            removed += 1;
        } else {
            kept += 1;
        }
    }
    println!("Removed {removed}, kept {kept}.");
    Ok(())
}

/// Write the starter config, unless there is one.
fn init(root: &Path) -> Result<()> {
    let path = root.join(TEAM_CONFIG);
    if path.exists() {
        println!(
            "{} already exists; edit it to change the team.",
            TEAM_CONFIG
        );
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, STARTER_CONFIG)
        .with_context(|| format!("can't write {}", path.display()))?;
    println!(
        "Wrote {TEAM_CONFIG}: a coder and a reviewer (team = \"pair\").\n\
         Edit it to pick roles, models and counts; delete it to run a single agent.\n\
         Try: concede run --dry-run \"your task\""
    );
    Ok(())
}

/// Start the run, print its events as they come, save the stream, and return the state.
fn follow(
    runner: &dyn AgentRunner,
    command: &concede_core::ClaudeCommand,
    mut save: Option<File>,
    team: &Team,
    style: &Style,
) -> Result<Run> {
    let mut process = runner.start(command)?;
    let mut run = Run::new();
    let mut stdout = std::io::stdout().lock();
    while let Some(line) = process.next_line() {
        let line = line.context("reading the agent's output")?;
        if let Some(file) = save.as_mut() {
            // A failed save shouldn't stop the run; the summary still prints.
            let _ = file.write_all(line.as_bytes());
            if !line.ends_with('\n') {
                let _ = file.write_all(b"\n");
            }
        }
        for event in run.apply_line(&line) {
            if let Some(text) = event_line(&run, &event, team, style) {
                let _ = writeln!(stdout, "{text}");
                let _ = stdout.flush();
            }
        }
    }
    let exit = process.finish()?;
    if !exit.success && run.result.is_none() {
        let stderr = exit.stderr.trim();
        bail!(
            "claude exited with {} before finishing{}",
            exit.code
                .map_or("a signal".to_owned(), |c| format!("code {c}")),
            if stderr.is_empty() {
                String::new()
            } else {
                format!(":\n{stderr}")
            }
        );
    }
    Ok(run)
}

/// One printed line for an event, or `None` for events not worth a line.
fn event_line(run: &Run, event: &RunEvent, team: &Team, style: &Style) -> Option<String> {
    // Sub-agents are indented under their parent; a mark (+ ✓ ✗ !) or two spaces come
    // first, so names line up either way.
    let name = |i: usize| style.role(&run.agents[i].role, i);
    let indent = |i: usize| "  ".repeat(run.agents[i].depth(run));
    Some(match event {
        RunEvent::Started { model } => style.dim(&format!(
            "  lead model: {}",
            model.as_deref().unwrap_or("Claude Code's default")
        )),
        RunEvent::AgentStarted { agent } => {
            let a = &run.agents[*agent];
            let mut line = format!(
                "{}{} {} {}",
                indent(*agent),
                style.ok("+"),
                name(*agent),
                style.dim(&a.task)
            );
            let limit = team
                .roles
                .iter()
                .find(|r| r.name == a.role)
                .map(|r| r.count);
            if let Some(limit) = limit
                && run.peak_of(&a.role) > limit as usize
            {
                line.push_str(&style.warn(&format!(
                    "  ({} {} at once; the config says {limit})",
                    run.peak_of(&a.role),
                    a.role
                )));
            } else if !team.is_solo() && run.running() > team.max_agents as usize {
                line.push_str(&style.warn(&format!(
                    "  ({} sub-agents at once; max_agents is {})",
                    run.running(),
                    team.max_agents
                )));
            }
            line
        }
        RunEvent::Tool { agent, activity } => {
            if activity.starts_with('→') {
                return None; // the sub-agent's own "+" line says it
            }
            format!("{}  {} {activity}", indent(*agent), name(*agent))
        }
        RunEvent::Said { agent, text } => {
            let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            format!(
                "{}  {} {}",
                indent(*agent),
                name(*agent),
                style.dim(&shorten(first, 110))
            )
        }
        RunEvent::Denied { agent, tool, what } => {
            let why = match concede_core::denial_hint(what) {
                Some(hint) => format!("{hint}; see `allow` in {TEAM_CONFIG}"),
                None => format!("not in `allow` in {TEAM_CONFIG}"),
            };
            let what = if what == tool {
                tool.clone()
            } else {
                shorten(what, 80)
            };
            format!(
                "{}{} {} {}",
                indent(*agent),
                style.bad("!"),
                name(*agent),
                style.bad(&format!("was refused {what} ({why})"))
            )
        }
        RunEvent::AgentFinished { agent } => {
            let a = &run.agents[*agent];
            let mark = match a.status {
                AgentStatus::Done => style.ok("✓"),
                _ => style.bad("✗"),
            };
            format!(
                "{}{mark} {} {}",
                indent(*agent),
                name(*agent),
                style.dim(&format!("{} · {}", a.status.label(), stats(a)))
            )
        }
        RunEvent::Result {
            is_error: true,
            text,
        } => {
            format!("{} {}", style.bad("✗ lead"), shorten(text, 200))
        }
        RunEvent::Result { .. } => return None, // the final one is printed in full below
    })
}

fn stats(agent: &concede_core::AgentState) -> String {
    let mut parts = vec![format!(
        "{} tool call{}",
        agent.tool_uses,
        if agent.tool_uses == 1 { "" } else { "s" }
    )];
    if let Some(t) = agent.tokens {
        parts.push(format!("{} tokens", thousands(t)));
    }
    if let Some(ms) = agent.duration_ms {
        parts.push(format!("{:.1}s", ms as f64 / 1000.0));
    }
    parts.join(" · ")
}

/// Where a live run worked, for the summary.
struct Live<'a> {
    root: &'a Path,
    paths: &'a RunPaths,
    here: bool,
    /// The short id of the commit Concede made on the run's branch.
    committed: Option<String>,
    /// The run changed nothing, so its worktree and branch were removed.
    cleaned: bool,
}

/// The table after a run: one row per agent, cost, where the changes are, the result.
fn print_summary(run: &Run, team: &Team, style: &Style, live: Option<Live<'_>>) {
    println!("\n{}", style.bold("Summary"));
    print!("{}", summary_table(run, team));
    if let Some(cost) = run.cost_usd {
        let per_model: Vec<String> = run
            .model_costs
            .iter()
            .map(|m| format!("{} ${:.3}", short_model(&m.model), m.cost_usd))
            .collect();
        println!("  cost: ${cost:.3} ({})", per_model.join(", "));
    }
    if !team.is_solo() && run.peak_running > team.max_agents as usize {
        println!(
            "  {}",
            style.warn(&format!(
                "the lead ran {} sub-agents at once; max_agents is {} (counts are guidance)",
                run.peak_running, team.max_agents
            ))
        );
    }
    let refused: usize = run.agents.iter().map(|a| a.denied.len()).sum();
    if refused > 0 {
        let who: Vec<String> = run
            .agents
            .iter()
            .filter(|a| !a.denied.is_empty())
            .map(|a| format!("{} {}", a.role, a.denied.len()))
            .collect();
        println!(
            "  {}",
            style.warn(&format!(
                "{refused} command{} refused ({}; marked ! above). Add rules under `allow` in \
                 {TEAM_CONFIG} if they should run.",
                if refused == 1 { " was" } else { "s were" },
                who.join(", ")
            ))
        );
    }
    if let Some(Live {
        root,
        paths,
        here,
        committed,
        cleaned,
    }) = live
    {
        let files = run.files_edited();
        if here {
            if files.is_empty() {
                println!("  no files changed");
            } else {
                println!("  changed in this checkout: {}", files.join(", "));
            }
        } else if let Some(commit) = committed {
            println!(
                "  committed {commit} on branch {} (worktree {})",
                style.bold(&paths.branch),
                relative(root, &paths.worktree)
            );
            println!("    see them: git diff ...{}", paths.branch);
            println!(
                "    keep them: git merge {}  ·  drop them: git worktree remove {} && git branch -D {}",
                paths.branch,
                relative(root, &paths.worktree),
                paths.branch
            );
        } else if files.is_empty() {
            println!(
                "  no files changed{}",
                if cleaned {
                    "; removed the run's worktree and branch"
                } else {
                    ""
                }
            );
        } else {
            println!(
                "  changes are uncommitted in {}",
                relative(root, &paths.worktree)
            );
        }
        println!(
            "  saved: {} (replay: concede run --replay {})",
            relative(root, &paths.stream),
            relative(root, &paths.stream)
        );
    }
    if let Some(result) = &run.result
        && !result.trim().is_empty()
    {
        println!("\n{}\n{}", style.bold("Result"), result.trim());
    }
}

/// The per-agent table, plain text (also used by tests).
fn summary_table(run: &Run, team: &Team) -> String {
    // An agent that never spoke has no model in the stream: show what it was set up with.
    let configured = |role: &str| {
        team.roles
            .iter()
            .find(|r| r.name == role)
            .map(|r| r.model.as_deref().unwrap_or("lead's"))
            .unwrap_or("?")
    };
    let rows: Vec<[String; 6]> = run
        .agents
        .iter()
        .map(|a| {
            let name = format!("{}{}", "  ".repeat(a.depth(run)), a.role);
            let status = if a.id == concede_core::agent_run::LEAD {
                if run.is_error {
                    "error"
                } else if run.result.is_some() {
                    "done"
                } else {
                    "running"
                }
                .to_owned()
            } else {
                a.status.label().to_owned()
            };
            [
                name,
                a.model
                    .as_deref()
                    .map(short_model)
                    .unwrap_or_else(|| configured(&a.role))
                    .to_owned(),
                status,
                a.tool_uses.to_string(),
                a.tokens.map(thousands).unwrap_or_else(|| "–".to_owned()),
                if a.edited.is_empty() {
                    "–".to_owned()
                } else {
                    a.edited.join(", ")
                },
            ]
        })
        .collect();
    let header = ["agent", "model", "status", "tools", "tokens", "changed"];
    let width = |c: usize| {
        rows.iter()
            .map(|r| r[c].chars().count())
            .chain([header[c].len()])
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<usize> = (0..5).map(width).collect();
    let mut out = String::new();
    let mut line = |cells: [&str; 6]| {
        let _ = write!(out, " ");
        for (c, cell) in cells.iter().enumerate().take(5) {
            let _ = write!(out, " {cell:<w$}", w = widths[c]);
        }
        let _ = writeln!(out, " {}", cells[5]);
    };
    line(header);
    for r in &rows {
        line([&r[0], &r[1], &r[2], &r[3], &r[4], &r[5]]);
    }
    out
}

fn where_label(root: &Path, workdir: &Path, paths: &RunPaths, here: bool) -> String {
    if here {
        "in this checkout".to_owned()
    } else {
        format!("in {} on branch {}", relative(root, workdir), paths.branch)
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(PathBuf::from)
        .unwrap_or_else(|_| path.to_owned())
        .display()
        .to_string()
}

/// `claude-sonnet-5-5` → `sonnet-5-5`: the family is what people compare.
fn short_model(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

fn thousands(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn pretty_json(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json)
        .and_then(|v| serde_json::to_string_pretty(&v))
        .unwrap_or_else(|_| json.to_owned())
}

/// Colours when printing to a terminal, none when piped or when `NO_COLOR` is set
/// (the no-color.org convention).
struct Style {
    color: bool,
}

/// Distinct, readable colours for agents (ANSI 256), the lead first; the same order as
/// the app's. Skips the amber/gold band so a coder's dot isn't mistaken for change heat
/// (run-overlay follow-up). Grey lead, then blue, green, magenta, violet, red.
const AGENT_COLORS: [u8; 6] = [252, 75, 114, 176, 141, 203];

impl Style {
    fn detect() -> Self {
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        Self { color }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    fn bold(&self, t: &str) -> String {
        self.paint("1", t)
    }
    fn dim(&self, t: &str) -> String {
        self.paint("2", t)
    }
    fn ok(&self, t: &str) -> String {
        self.paint("32", t)
    }
    fn bad(&self, t: &str) -> String {
        self.paint("31", t)
    }
    fn warn(&self, t: &str) -> String {
        self.paint("33", t)
    }

    /// An agent's name, padded so activities line up, in its own colour.
    fn role(&self, role: &str, index: usize) -> String {
        let padded = format!("{role:<9}");
        let color = AGENT_COLORS[index % AGENT_COLORS.len()];
        self.paint(&format!("38;5;{color}"), &padded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: &str =
        include_str!("../../concede-core/tests/fixtures/claude-code/team-run.jsonl");

    fn plain() -> Style {
        Style { color: false }
    }

    fn pair() -> Team {
        TeamFile::parse("team = 'pair'")
            .and_then(|f| f.resolve(&TeamOverrides::default()))
            .expect("team")
    }

    fn live_lines() -> Vec<String> {
        let mut run = Run::new();
        let team = pair();
        let mut lines = Vec::new();
        for line in PROBE.lines() {
            for event in run.apply_line(line) {
                lines.extend(event_line(&run, &event, &team, &plain()));
            }
        }
        lines
    }

    #[test]
    fn the_live_view_names_who_does_what() {
        let lines = live_lines();
        let has = |needle: &str| lines.iter().any(|l| l.contains(needle));
        assert!(has("+ coder     Add is_even to calc.py"), "{lines:#?}");
        assert!(has("coder     Edit calc.py"));
        assert!(has("✓ coder     done · 2 tool calls · 7.0k tokens · 4.2s"));
        assert!(has("! tester    was refused $ python3 -m unittest"));
        assert!(has("each part of a chained command must be allowed"));
        assert!(has("lead model: claude-haiku-5-5"));
        assert!(!has("→ coder"), "starts are shown once, as +");
    }

    #[test]
    fn sub_agent_lines_are_indented_under_the_lead() {
        let lines = live_lines();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("    coder     Read calc.py"))
        );
        assert!(lines.iter().any(|l| l.starts_with("  lead      $ python3")));
    }

    #[test]
    fn the_summary_table_has_a_row_per_agent() {
        let run = Run::from_stream(PROBE);
        let table = summary_table(&run, &pair());
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 4, "{table}");
        assert!(lines[0].contains("agent") && lines[0].contains("changed"));
        assert!(lines[1].contains("lead") && lines[1].contains("haiku-5-5"));
        assert!(lines[2].contains("  coder") && lines[2].contains("sonnet-5-5"));
        assert!(lines[2].ends_with("calc.py"));
        assert!(lines[3].ends_with("test_calc.py"));
    }

    #[test]
    fn counts_over_the_config_are_flagged() {
        let team = TeamFile::parse("team = 'pair'\nmax_agents = 1")
            .and_then(|f| f.resolve(&TeamOverrides::default()))
            .expect("team");
        let mut run = Run::new();
        let mut lines = Vec::new();
        for id in ["a", "b"] {
            let line = format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Agent","input":{{"subagent_type":"coder","description":"part {id}"}}}}]}}}}"#
            );
            for event in run.apply_line(&line) {
                lines.extend(event_line(&run, &event, &team, &plain()));
            }
        }
        assert!(
            lines[1].contains("(2 coder at once; the config says 1)"),
            "{lines:#?}"
        );
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(7002), "7.0k");
        assert_eq!(thousands(2_500_000), "2.5M");
        assert_eq!(short_model("claude-opus-5-5"), "opus-5-5");
        assert_eq!(short_model("gpt-x"), "gpt-x");
        assert_eq!(shorten("abcdef", 4), "abc…");
    }

    #[test]
    fn colour_is_off_when_piped() {
        assert_eq!(plain().bold("x"), "x");
        assert_eq!(Style { color: true }.bold("x"), "\x1b[1mx\x1b[0m");
    }
}
