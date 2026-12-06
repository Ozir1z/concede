//! An optional team of sub-agents for an agent run (ADR 0027).
//!
//! A repo may hold `.concede/agents.toml`; without it a run is one agent ("solo"). A team is
//! a preset (`pair`, `team`) or a custom list of roles, each with its own model, prompt,
//! tools and count. Claude Code does the orchestrating: this module only turns the config
//! into the `claude` command line, the `--agents` JSON and the lead's instructions.
//! Everything here is pure, so it is unit-tested without starting anything.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where a repo's team config lives, relative to its root.
pub const TEAM_CONFIG: &str = ".concede/agents.toml";

/// Tools a role gets when it doesn't name its own: enough to read, change and test code.
const CODE_TOOLS: &[&str] = &["Read", "Grep", "Glob", "Edit", "Write", "Bash"];
/// Tools for roles that only look: reviewing never edits.
const READ_TOOLS: &[&str] = &["Read", "Grep", "Glob", "Bash"];
const DOC_TOOLS: &[&str] = &["Read", "Grep", "Glob", "Edit", "Write"];
/// Concede's decision-log tools. Every sub-agent gets them on top of its role's tools, so
/// it records its own decisions instead of the lead retelling them (ADR 0027). In a repo
/// without Concede's MCP server they simply don't exist and are ignored.
const DECISION_TOOLS: &[&str] = &["mcp__concede__record_decision", "mcp__concede__why"];

/// Shell commands every run may use without asking: builds, tests and read-only git, in
/// the permission-rule syntax of Claude Code (`Bash(<prefix>:*)`). Anything else is denied
/// in a headless run, and the run view shows the denial.
pub const DEFAULT_ALLOW: &[&str] = &[
    "Bash(cargo build:*)",
    "Bash(cargo test:*)",
    "Bash(cargo check:*)",
    "Bash(cargo clippy:*)",
    "Bash(cargo fmt:*)",
    "Bash(dotnet build:*)",
    "Bash(dotnet test:*)",
    "Bash(npm test:*)",
    "Bash(npm run test:*)",
    "Bash(npm run build:*)",
    "Bash(npx vitest:*)",
    "Bash(npx jest:*)",
    "Bash(pytest:*)",
    "Bash(python -m pytest:*)",
    "Bash(python3 -m pytest:*)",
    "Bash(python -m unittest:*)",
    "Bash(python3 -m unittest:*)",
    "Bash(go test:*)",
    "Bash(go build:*)",
    "Bash(git status:*)",
    "Bash(git diff:*)",
    "Bash(git log:*)",
    "Bash(ls:*)",
    // Concede's own MCP tools (decision log), when the repo has them set up.
    "mcp__concede__record_decision",
    "mcp__concede__why",
];

/// A team config that can't be used, with a message meant for the person who wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamError(pub String);

impl fmt::Display for TeamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TeamError {}

fn err(message: impl Into<String>) -> TeamError {
    TeamError(message.into())
}

/// The built-in team shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    /// One agent, no sub-agents: the default.
    Solo,
    /// A coder and a reviewer.
    Pair,
    /// A coder, a tester and a docs writer, led by the main agent.
    Team,
    /// Only the roles the config lists.
    Custom,
}

impl Preset {
    pub const ALL: [Preset; 4] = [Preset::Solo, Preset::Pair, Preset::Team, Preset::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Preset::Solo => "solo",
            Preset::Pair => "pair",
            Preset::Team => "team",
            Preset::Custom => "custom",
        }
    }

    pub fn parse(text: &str) -> Result<Self, TeamError> {
        Preset::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| {
                err(format!(
                    "unknown team `{text}`: use solo, pair, team or custom"
                ))
            })
    }

    /// The roles this preset starts from.
    fn roles(self) -> Vec<Role> {
        match self {
            Preset::Solo | Preset::Custom => Vec::new(),
            Preset::Pair => vec![Role::coder(), Role::reviewer()],
            Preset::Team => vec![Role::coder(), Role::tester(), Role::docs()],
        }
    }
}

/// `.concede/agents.toml` as written. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamFile {
    /// `solo`, `pair`, `team` or `custom`. Default: `custom` when roles are listed, else `solo`.
    pub team: Option<String>,
    /// The lead's model; default: Claude Code's own.
    pub model: Option<String>,
    /// At most this many sub-agents at once (guidance for the lead).
    pub max_agents: Option<u32>,
    /// Extra permission rules, e.g. `"Bash(make test:*)"`, on top of [`DEFAULT_ALLOW`].
    #[serde(default)]
    pub allow: Vec<String>,
    /// Roles: new ones, or changes to a preset's role with the same name.
    #[serde(default, rename = "agent")]
    pub agents: Vec<RoleFile>,
}

/// One `[[agent]]` table. Fields left out keep the preset's value (or the default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleFile {
    pub name: String,
    pub description: Option<String>,
    pub model: Option<String>,
    pub count: Option<u32>,
    pub tools: Option<Vec<String>>,
    pub prompt: Option<String>,
}

/// A role the lead can hand work to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// The sub-agent type Claude Code knows it by: lowercase letters, digits and dashes.
    pub name: String,
    /// When the lead should use it (Claude Code shows this to the lead).
    pub description: String,
    /// `haiku`, `sonnet`, `opus`, `inherit` or a full model id; `None` inherits the lead's.
    pub model: Option<String>,
    /// How many of this role may run at once (guidance for the lead).
    pub count: u32,
    pub tools: Vec<String>,
    /// The role's own instructions.
    pub prompt: String,
}

fn tools(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| (*t).to_owned()).collect()
}

impl Role {
    fn coder() -> Self {
        Self {
            name: "coder".into(),
            description: "Writes and changes production code. Use it for every code edit.".into(),
            model: None,
            count: 1,
            tools: tools(CODE_TOOLS),
            prompt: "You are the coder. Make the smallest correct change that does what you \
                     were asked, in the style of the surrounding code. Build it if the project \
                     has a build. Don't write tests unless asked. End with the files you \
                     changed and any open questions."
                .into(),
        }
    }

    fn reviewer() -> Self {
        Self {
            name: "reviewer".into(),
            description: "Reviews a finished change for bugs and missed cases. Read-only.".into(),
            model: None,
            count: 1,
            tools: tools(READ_TOOLS),
            prompt: "You are the reviewer. Read the change (git diff) and the code around it. \
                     Report real problems only: bugs, missed cases, broken conventions, each \
                     with file and line. Don't edit files. Say plainly when it looks right."
                .into(),
        }
    }

    fn tester() -> Self {
        Self {
            name: "tester".into(),
            description: "Writes and runs tests for a change. Use it after code changes.".into(),
            model: None,
            count: 1,
            tools: tools(CODE_TOOLS),
            prompt: "You are the tester. Add or update tests for the change, next to the \
                     existing ones and in their style, then run them. Report what you covered \
                     and the test output. Don't change production code; report a bug instead."
                .into(),
        }
    }

    fn docs() -> Self {
        Self {
            name: "docs".into(),
            description: "Updates docs and comments for a change. Use it last.".into(),
            model: Some("haiku".into()),
            count: 1,
            tools: tools(DOC_TOOLS),
            prompt: "You are the docs writer. Update the README, docs and doc comments that the \
                     change made wrong or incomplete. Keep it short. Don't touch code logic."
                .into(),
        }
    }

    /// A role from scratch, for one a custom team names.
    fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            description: format!("The {name} role."),
            model: None,
            count: 1,
            tools: tools(CODE_TOOLS),
            prompt: String::new(),
        }
    }

    fn apply(&mut self, file: &RoleFile) {
        if let Some(d) = &file.description {
            self.description = d.clone();
        }
        if let Some(m) = &file.model {
            self.model = Some(m.clone());
        }
        if let Some(c) = file.count {
            self.count = c;
        }
        if let Some(t) = &file.tools {
            self.tools = t.clone();
        }
        if let Some(p) = &file.prompt {
            self.prompt = p.clone();
        }
    }
}

/// A resolved team: what a run is started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    pub preset: Preset,
    /// The lead's model; `None` uses Claude Code's default.
    pub model: Option<String>,
    /// Empty for solo.
    pub roles: Vec<Role>,
    pub max_agents: u32,
    /// Permission rules for the whole run.
    pub allow: Vec<String>,
    /// The decision-log intent every agent of the run records under, so the run reads as
    /// one story (ADR 0028 §4). Set per run by `concede run`.
    pub intent: Option<String>,
}

impl Default for Team {
    fn default() -> Self {
        Self {
            preset: Preset::Solo,
            model: None,
            roles: Vec::new(),
            max_agents: 1,
            allow: tools(DEFAULT_ALLOW),
            intent: None,
        }
    }
}

/// What the command line can override on top of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamOverrides {
    pub team: Option<String>,
    pub model: Option<String>,
}

impl TeamFile {
    pub fn parse(text: &str) -> Result<Self, TeamError> {
        toml::from_str(text).map_err(|e| err(format!("{TEAM_CONFIG}: {}", e.message())))
    }

    /// Read a repo's config; a missing file is an empty one (solo).
    pub fn load(root: &Path) -> Result<Self, TeamError> {
        let path = root.join(TEAM_CONFIG);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(err(format!("couldn't read {}: {e}", path.display()))),
        }
    }

    /// Resolve presets and overrides into the team a run uses, checking it on the way.
    pub fn resolve(&self, overrides: &TeamOverrides) -> Result<Team, TeamError> {
        let preset = match overrides.team.as_deref().or(self.team.as_deref()) {
            Some(name) => Preset::parse(name)?,
            None if self.agents.is_empty() => Preset::Solo,
            None => Preset::Custom,
        };
        let mut roles = preset.roles();
        if preset != Preset::Solo {
            for file in &self.agents {
                check_name(&file.name)?;
                match roles.iter_mut().find(|r| r.name == file.name) {
                    Some(role) => role.apply(file),
                    None => {
                        let mut role = Role::named(&file.name);
                        role.apply(file);
                        roles.push(role);
                    }
                }
            }
        }
        if preset == Preset::Custom && roles.is_empty() {
            return Err(err(
                "a custom team needs at least one [[agent]] with a name and a prompt",
            ));
        }
        for role in &roles {
            if role.prompt.trim().is_empty() {
                return Err(err(format!("agent `{}` needs a prompt", role.name)));
            }
            if role.count == 0 {
                return Err(err(format!(
                    "agent `{}`: count must be at least 1",
                    role.name
                )));
            }
            if role.tools.is_empty() {
                return Err(err(format!(
                    "agent `{}` needs at least one tool",
                    role.name
                )));
            }
            if let Some(model) = &role.model {
                check_model(model)?;
            }
        }
        let model = overrides.model.clone().or_else(|| self.model.clone());
        if let Some(model) = &model {
            check_model(model)?;
        }
        let total: u32 = roles.iter().map(|r| r.count).sum();
        let max_agents = match self.max_agents {
            Some(0) => return Err(err("max_agents must be at least 1")),
            Some(n) => n,
            None => total.max(1),
        };
        let mut allow = tools(DEFAULT_ALLOW);
        for rule in &self.allow {
            if !allow.contains(rule) {
                allow.push(rule.clone());
            }
        }
        Ok(Team {
            preset,
            model,
            roles,
            max_agents,
            allow,
            intent: None,
        })
    }
}

fn check_name(name: &str) -> Result<(), TeamError> {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-');
    if ok {
        Ok(())
    } else {
        Err(err(format!(
            "agent name `{name}`: use lowercase letters, digits and dashes (like `api-tester`)"
        )))
    }
}

fn check_model(model: &str) -> Result<(), TeamError> {
    let ok = !model.trim().is_empty() && !model.chars().any(char::is_whitespace);
    if ok {
        Ok(())
    } else {
        Err(err(format!(
            "model `{model}`: use haiku, sonnet, opus, inherit or a full model id"
        )))
    }
}

/// The `claude` invocation for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeCommand {
    pub program: String,
    pub args: Vec<String>,
    /// Where it runs.
    pub cwd: PathBuf,
}

impl ClaudeCommand {
    /// The command as one shell-ish line, for `--dry-run` and logs.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(shell_quote)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c));
    if plain {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// Rules every sub-agent gets after its own prompt: it can't see the lead's instructions.
const ROLE_RULES: &str = "\n\nRules for this run: you work in a checkout made for this task; use \
    paths relative to the working directory. Don't commit, push or switch branches: Concede \
    commits the result. Run each shell command on its own and plainly, e.g. `python3 -m \
    unittest -v`: don't add `; echo $?`, `&&` or pipes, since the exit status is reported to \
    you anyway and chained commands are refused. Builds, tests and read-only commands are \
    allowed; if a command is refused, say so in your report instead of working around it. If \
    the record_decision tool is available, record your own changes with it as this \
    repository's instructions describe; the lead won't record them for you.";

/// One entry of Claude Code's `--agents` JSON.
#[derive(Debug, Clone, Serialize)]
struct AgentDef<'a> {
    description: &'a str,
    prompt: String,
    tools: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
}

/// A role's tools plus the decision-log tools it doesn't list yet.
fn with_decision_tools(tools: &[String]) -> Vec<&str> {
    let mut all: Vec<&str> = tools.iter().map(String::as_str).collect();
    for t in DECISION_TOOLS {
        if !all.contains(t) {
            all.push(t);
        }
    }
    all
}

impl Team {
    pub fn is_solo(&self) -> bool {
        self.roles.is_empty()
    }

    /// The line that gives the run's decisions one intent, when the run has one.
    fn intent_rule(&self) -> Option<String> {
        self.intent.as_ref().map(|intent| {
            format!(
                "If you record decisions with record_decision, pass intent `{intent}` for \
                 every one: this run is one story."
            )
        })
    }

    /// The `--agents` JSON, or `None` for solo.
    pub fn agents_json(&self) -> Option<String> {
        if self.is_solo() {
            return None;
        }
        let defs: BTreeMap<&str, AgentDef<'_>> = self
            .roles
            .iter()
            .map(|r| {
                (
                    r.name.as_str(),
                    AgentDef {
                        description: &r.description,
                        prompt: match self.intent_rule() {
                            Some(rule) => format!("{}{ROLE_RULES} {rule}", r.prompt.trim_end()),
                            None => format!("{}{ROLE_RULES}", r.prompt.trim_end()),
                        },
                        tools: with_decision_tools(&r.tools),
                        model: r.model.as_deref(),
                    },
                )
            })
            .collect();
        serde_json::to_string(&defs).ok()
    }

    /// What the lead is told: its team, and the run's intent. `None` for solo without one.
    pub fn lead_instructions(&self) -> Option<String> {
        if self.is_solo() {
            return self.intent_rule();
        }
        let mut text = String::from(
            "You lead a team of sub-agents. Plan the work, hand each part to the right \
             sub-agent with the Agent tool, wait for their reports, and check the result. \
             Don't edit files yourself when a sub-agent's role covers it.\n\nYour team:\n",
        );
        for role in &self.roles {
            let model = role.model.as_deref().unwrap_or("same as yours");
            let count = match role.count {
                1 => "at most 1 at a time".to_owned(),
                n => format!("up to {n} at a time"),
            };
            text.push_str(&format!(
                "- {} ({count}, model {model}): {}\n",
                role.name, role.description
            ));
        }
        let order = match self.preset {
            Preset::Pair => {
                "Order: the coder makes the change. Start the reviewer only after the coder has \
                 reported. If the reviewer finds real problems, the coder fixes them, once."
            }
            Preset::Team => {
                "Order: the coder makes the change. Then the tester adds and runs tests; if \
                 they fail because of the code, the coder fixes it. The docs writer always goes \
                 last, even for a small change: it decides whether anything needs updating."
            }
            Preset::Solo | Preset::Custom => {
                "Decide the order yourself from the roles' descriptions."
            }
        };
        text.push_str(&format!(
            "\n{order} Start a sub-agent only when what it needs is ready, and never with a \
             placeholder task.\n\
             Run at most {} sub-agents at the same time in total.\n\
             Give each sub-agent a self-contained task: it can't see this conversation.\n\
             Sub-agents report back on their own when they finish: don't start an agent to wait \
             for another, and don't start the same task twice.\n\
             Run each shell command on its own and plainly (no `; echo $?`, `&&` or pipes); \
             builds, tests and read-only commands are allowed, others are refused.\n\
             Don't commit, push or switch branches: Concede commits the result on this run's \
             branch.\n\
             Sub-agents record their own decisions in the decision log; record only the \
             decisions you make yourself, and don't repeat theirs.\n\
             End with a short summary: what changed, what each sub-agent did, and what is \
             still open. Don't call the work uncommitted: Concede commits it when you finish.",
            self.max_agents
        ));
        if let Some(rule) = self.intent_rule() {
            text.push_str(&format!(
                "\n{rule} Tell each sub-agent's task nothing about it: \
                                   they know already."
            ));
        }
        Some(text)
    }

    /// The headless `claude` command for `task`, run in `cwd`. `exclude_memory` lists
    /// `CLAUDE.md` files Claude Code must not load (see `agent_run::duplicate_memory`).
    pub fn command(&self, task: &str, cwd: &Path, exclude_memory: &[PathBuf]) -> ClaudeCommand {
        let mut args: Vec<String> = vec![
            "-p".into(),
            task.into(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--permission-mode".into(),
            "acceptEdits".into(),
        ];
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        if let Some(json) = self.agents_json() {
            args.extend(["--agents".into(), json]);
        }
        if let Some(lead) = self.lead_instructions() {
            args.extend(["--append-system-prompt".into(), lead]);
        }
        if !exclude_memory.is_empty() {
            let paths: Vec<String> = exclude_memory
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let settings = serde_json::json!({ "claudeMdExcludes": paths });
            args.extend(["--settings".into(), settings.to_string()]);
        }
        // Last, because it takes a list: anything after it would be read as a rule.
        args.push("--allowedTools".into());
        args.extend(self.allow.iter().cloned());
        ClaudeCommand {
            program: "claude".into(),
            args,
            cwd: cwd.to_owned(),
        }
    }

    /// A one-line description, e.g. `pair: coder (sonnet), reviewer`.
    pub fn summary(&self) -> String {
        if self.is_solo() {
            return match &self.model {
                Some(m) => format!("solo ({m})"),
                None => "solo".to_owned(),
            };
        }
        let roles: Vec<String> = self
            .roles
            .iter()
            .map(|r| {
                let mut s = r.name.clone();
                if r.count > 1 {
                    s.push_str(&format!(" ×{}", r.count));
                }
                if let Some(m) = &r.model {
                    s.push_str(&format!(" ({m})"));
                }
                s
            })
            .collect();
        format!("{}: {}", self.preset.name(), roles.join(", "))
    }
}

/// A commented starter config, written by `concede run --init`.
pub const STARTER_CONFIG: &str = r#"# Concede agent team (ADR 0027). Delete this file to run a single agent.
#
# team: solo (one agent), pair (coder + reviewer), team (coder + tester + docs)
#       or custom (only the [[agent]] roles below).
team = "pair"

# The lead agent's model: haiku, sonnet, opus or a full model id. Default: Claude Code's.
# model = "sonnet"

# At most this many sub-agents at the same time (guidance for the lead).
# max_agents = 2

# Extra shell commands the agents may run, on top of builds, tests and read-only git.
# allow = ["Bash(make test:*)"]

# Change a preset's role by name, or add your own. Leave out what you don't change.
# [[agent]]
# name = "coder"
# model = "sonnet"
#
# [[agent]]
# name = "security"
# description = "Checks a change for security problems. Read-only."
# model = "opus"
# tools = ["Read", "Grep", "Glob"]
# prompt = "You review changes for security problems only. Report each with file and line."
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(text: &str) -> Result<Team, TeamError> {
        TeamFile::parse(text)?.resolve(&TeamOverrides::default())
    }

    #[test]
    fn no_config_is_solo() {
        let team = TeamFile::default()
            .resolve(&TeamOverrides::default())
            .expect("team");
        assert!(team.is_solo());
        assert_eq!(team.preset, Preset::Solo);
        assert_eq!(team.agents_json(), None);
        assert_eq!(team.lead_instructions(), None);
        assert_eq!(team.summary(), "solo");
    }

    #[test]
    fn a_missing_file_loads_as_solo() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(TeamFile::load(dir.path()), Ok(TeamFile::default()));
    }

    #[test]
    fn presets_have_their_roles() {
        let names = |t: &Team| t.roles.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(&resolve("team = 'pair'").expect("pair")),
            ["coder", "reviewer"]
        );
        assert_eq!(
            names(&resolve("team = 'TEAM'").expect("team")),
            ["coder", "tester", "docs"]
        );
    }

    #[test]
    fn roles_change_a_presets_role_or_add_one() {
        let team = resolve(
            r#"
            team = "pair"
            [[agent]]
            name = "coder"
            model = "opus"
            count = 2
            [[agent]]
            name = "security"
            model = "haiku"
            tools = ["Read"]
            prompt = "Look for security bugs."
            "#,
        )
        .expect("team");
        assert_eq!(team.roles.len(), 3);
        assert_eq!(team.roles[0].model.as_deref(), Some("opus"));
        assert_eq!(team.roles[0].count, 2);
        assert!(
            team.roles[0].prompt.contains("coder"),
            "keeps the preset prompt"
        );
        assert_eq!(team.roles[2].tools, ["Read"]);
        assert_eq!(team.max_agents, 4);
        assert_eq!(
            team.summary(),
            "pair: coder ×2 (opus), reviewer, security (haiku)"
        );
    }

    #[test]
    fn listing_roles_without_a_team_makes_a_custom_one() {
        let team = resolve("[[agent]]\nname = 'a'\nprompt = 'p'").expect("team");
        assert_eq!(team.preset, Preset::Custom);
        assert_eq!(team.roles.len(), 1);
    }

    #[test]
    fn solo_ignores_listed_roles() {
        let team = resolve("team = 'solo'\n[[agent]]\nname = 'a'\nprompt = 'p'").expect("team");
        assert!(team.is_solo());
    }

    #[test]
    fn overrides_win_over_the_file() {
        let file = TeamFile::parse("team = 'pair'\nmodel = 'haiku'").expect("file");
        let team = file
            .resolve(&TeamOverrides {
                team: Some("solo".into()),
                model: Some("opus".into()),
            })
            .expect("team");
        assert!(team.is_solo());
        assert_eq!(team.model.as_deref(), Some("opus"));
        assert_eq!(team.summary(), "solo (opus)");
    }

    #[test]
    fn bad_configs_say_what_is_wrong() {
        let msg = |t: &str| resolve(t).expect_err("should fail").0;
        assert!(msg("team = 'crowd'").contains("unknown team"));
        assert!(msg("team = 'custom'").contains("at least one"));
        assert!(msg("[[agent]]\nname = 'Bad Name'\nprompt = 'p'").contains("lowercase"));
        assert!(msg("[[agent]]\nname = 'a'").contains("needs a prompt"));
        assert!(msg("[[agent]]\nname = 'a'\nprompt = 'p'\ncount = 0").contains("count"));
        assert!(msg("[[agent]]\nname = 'a'\nprompt = 'p'\ntools = []").contains("tool"));
        assert!(msg("team = 'pair'\nmodel = 'not a model'").contains("model"));
        assert!(msg("team = 'pair'\nmax_agents = 0").contains("max_agents"));
        assert!(msg("teams = 'pair'").contains("agents.toml"));
    }

    #[test]
    fn extra_allow_rules_are_added_once() {
        let team = resolve("allow = ['Bash(make test:*)', 'Bash(cargo test:*)']").expect("t");
        assert_eq!(team.allow.len(), DEFAULT_ALLOW.len() + 1);
        assert!(team.allow.contains(&"Bash(make test:*)".to_owned()));
    }

    #[test]
    fn agents_json_is_what_claude_code_reads() {
        let team = resolve("team = 'team'").expect("team");
        let json: serde_json::Value =
            serde_json::from_str(&team.agents_json().expect("json")).expect("valid");
        assert_eq!(json["docs"]["model"], "haiku");
        assert!(json["coder"].get("model").is_none(), "inherits when unset");
        let tools: Vec<&str> = json["docs"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|t| t.as_str())
            .collect();
        assert!(tools.contains(&"Edit"), "the role's own tools");
        assert!(
            tools.contains(&"mcp__concede__record_decision")
                && tools.contains(&"mcp__concede__why"),
            "every sub-agent can use the decision log: {tools:?}"
        );
        assert!(json["reviewer"].is_null());
        let prompt = json["tester"]["prompt"].as_str().expect("prompt");
        assert!(prompt.starts_with("You are the tester."));
        assert!(
            prompt.contains("Rules for this run"),
            "sub-agents get the rules too"
        );
    }

    #[test]
    fn decision_tools_are_not_listed_twice() {
        let team =
            resolve("[[agent]]\nname = 'a'\nprompt = 'p'\ntools = ['Read', 'mcp__concede__why']")
                .expect("team");
        let json: serde_json::Value =
            serde_json::from_str(&team.agents_json().expect("json")).expect("valid");
        assert_eq!(
            json["a"]["tools"],
            serde_json::json!(["Read", "mcp__concede__why", "mcp__concede__record_decision"])
        );
    }

    #[test]
    fn a_runs_intent_reaches_every_agent() {
        let mut team = resolve("team = 'pair'").expect("team");
        assert!(!team.agents_json().expect("json").contains("intent `"));
        team.intent = Some("add-retry".into());
        let json: serde_json::Value =
            serde_json::from_str(&team.agents_json().expect("json")).expect("valid");
        let coder = json["coder"]["prompt"].as_str().expect("prompt");
        assert!(coder.contains("intent `add-retry`"), "{coder}");
        assert!(
            team.lead_instructions()
                .expect("lead")
                .contains("intent `add-retry`")
        );
        let mut solo = Team::default();
        assert_eq!(solo.lead_instructions(), None);
        solo.intent = Some("add-retry".into());
        assert!(
            solo.lead_instructions()
                .expect("solo gets it too")
                .contains("add-retry")
        );
    }

    #[test]
    fn excluded_memory_files_go_in_settings() {
        let team = resolve("team = 'pair'").expect("team");
        let cmd = team.command("x", Path::new("/r/wt"), &[PathBuf::from("/r/CLAUDE.md")]);
        let at = cmd
            .args
            .iter()
            .position(|a| a == "--settings")
            .expect("settings");
        assert_eq!(cmd.args[at + 1], r#"{"claudeMdExcludes":["/r/CLAUDE.md"]}"#);
        let none = team.command("x", Path::new("/r"), &[]);
        assert!(!none.args.iter().any(|a| a == "--settings"));
    }

    #[test]
    fn lead_instructions_name_roles_counts_and_the_limit() {
        let team = resolve("team = 'pair'\nmax_agents = 1\n[[agent]]\nname = 'coder'\ncount = 3")
            .expect("team");
        let text = team.lead_instructions().expect("text");
        assert!(text.contains("- coder (up to 3 at a time, model same as yours)"));
        assert!(text.contains("- reviewer (at most 1 at a time"));
        assert!(text.contains("at most 1 sub-agents at the same time"));
        assert!(text.contains("on its own and plainly"));
        assert!(text.contains("don't start an agent to wait"));
        assert!(text.contains("Start the reviewer only after the coder has reported"));
        assert!(text.contains("Don't call the work uncommitted"));
        assert!(text.contains("Don't commit"));
    }

    #[test]
    fn command_line_for_a_team() {
        let team = resolve("team = 'pair'\nmodel = 'haiku'").expect("team");
        let cmd = team.command("Add is_even", Path::new("/work/acme"), &[]);
        assert_eq!(cmd.program, "claude");
        assert_eq!(&cmd.args[..2], ["-p", "Add is_even"]);
        let has = |flag: &str| cmd.args.iter().any(|a| a == flag);
        assert!(has("stream-json") && has("--verbose") && has("acceptEdits"));
        assert!(has("--agents") && has("--append-system-prompt"));
        let model = cmd.args.iter().position(|a| a == "--model").expect("model");
        assert_eq!(cmd.args[model + 1], "haiku");
        let allow = cmd
            .args
            .iter()
            .position(|a| a == "--allowedTools")
            .expect("allow");
        assert_eq!(
            cmd.args.len() - allow - 1,
            team.allow.len(),
            "rules come last"
        );
        assert!(cmd.display().starts_with("claude -p 'Add is_even'"));
    }

    #[test]
    fn solo_command_has_no_team_flags() {
        let team = TeamFile::default()
            .resolve(&TeamOverrides::default())
            .expect("team");
        let cmd = team.command("x", Path::new("."), &[]);
        assert!(!cmd.args.iter().any(|a| a == "--agents" || a == "--model"));
        assert!(!cmd.args.iter().any(|a| a == "--append-system-prompt"));
    }

    #[test]
    fn the_starter_config_parses_as_a_pair() {
        let team = resolve(STARTER_CONFIG).expect("starter");
        assert_eq!(team.preset, Preset::Pair);
    }

    #[test]
    fn shell_quoting_for_display() {
        assert_eq!(shell_quote("plain-arg"), "plain-arg");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }
}
