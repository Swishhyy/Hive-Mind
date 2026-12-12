use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provider {
    Ollama { endpoint: String, model: String },
    OpenAiCompatible { endpoint: String, model: String, api_key_env: Option<String> },
    McpTool { server: crate::mcp::Server, tool: String },
    Command {
        program: String,
        args: Vec<String>,
        /// A name for a second sign-in. The official CLI keeps it in its own folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        /// Which model the tool should use. None leaves the tool's own setting.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// How hard it thinks. None means medium, so nothing runs at a higher level unasked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub role: String,
    /// Roles held besides `role`. An AI can lead the team and also do work in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_roles: Vec<String>,
    #[serde(default)]
    pub rules: String,
    /// Rule files from the project's `rules/` folder, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_files: Vec<String>,
    pub provider: Provider,
    pub concurrency: usize,
    /// MCP servers this AI may use, by name. Their tools act outside the folder permissions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<String>,
}
impl Agent {
    pub fn roles(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.role.as_str()).chain(self.more_roles.iter().map(String::as_str))
            .filter(|role| !role.trim().is_empty())
    }

    pub fn has(&self, role: &str) -> bool {
        self.roles().any(|held| held.eq_ignore_ascii_case(role))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assistant {
    pub rules: String,
    pub coordinator: String,
    pub members: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub vault: PathBuf,
    /// The imported vaults a chat reads. Set for each reply; None reads every note.
    #[serde(skip)]
    pub chat_vaults: Option<Vec<String>>,
    #[serde(default)]
    pub autonomy: crate::policy::Policy,
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, crate::mcp::Server>,
    pub agents: BTreeMap<String, Agent>,
    pub assistants: BTreeMap<String, Assistant>,
    #[serde(default)]
    pub dynamic_delegation: bool,
    #[serde(default = "default_depth")]
    pub max_delegation_depth: usize,
    #[serde(default)]
    pub git_worktrees: bool,
    pub max_parallel: usize,
    pub max_tasks: usize,
    pub timeout_secs: u64,
    pub context_chars: usize,
    #[serde(default)]
    pub team: Team,
    /// The user's own folder, where command-line AIs run. Only the server operator sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_folder: Option<WorkFolder>,
    #[serde(default)]
    pub git: GitSettings,
    /// Commands that must pass after the AIs change files. Only the server operator sets them.
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub limits: Limits,
    /// The AIs past those limits for this reply, with why. Set for each reply.
    #[serde(skip)]
    pub over: BTreeMap<String, String>,
    /// The user let this one reply go to another AI, or past a limit if there is no other.
    #[serde(skip)]
    pub any_ai: bool,
}

/// One validation command, run in the folder without a shell.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Reported when it fails, without blocking the reply.
    #[serde(default)]
    pub optional: bool,
}

/// The user's own ceiling on how much of an account is used, in percent. Off unless set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Limits {
    /// For windows of a day or less, such as the 5-hour one.
    #[serde(default)]
    pub short: Option<u8>,
    /// For the weekly window and plan limits.
    #[serde(default)]
    pub weekly: Option<u8>,
}

/// How a saved chat is named: the AI, then the thread if it is not the AI's first chat.
pub fn chat_key(with: &str, thread: Option<uuid::Uuid>) -> String {
    match thread {
        Some(thread) => format!("{with}.{thread}"),
        None => with.to_owned(),
    }
}

impl Config {
    /// Every limit that must be above zero for anything to run.
    pub fn limits_positive(&self) -> bool {
        self.max_parallel > 0 && self.max_tasks > 0 && self.timeout_secs > 0 && self.agents.values().all(|a| a.concurrency > 0)
    }

    /// The MCP servers to hand an AI, if the workspace allows them at all.
    pub fn tools_for(&self, agent: &str) -> Vec<(String, crate::mcp::Server)> {
        if !(self.autonomy.allow_mcp_servers && self.autonomy.allow_mcp_calls) { return Vec::new(); }
        self.agents.get(agent).into_iter().flat_map(|profile| &profile.mcp)
            .filter(|name| crate::library::valid_id(name))
            .filter_map(|name| Some((name.clone(), self.mcp_servers.get(name)?.clone())))
            .filter(|(_, server)| server.check().is_ok())
            .collect()
    }
}

/// What Hive-Mind does with Git after the AIs change files. Both are off unless asked for.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GitSettings {
    pub auto_commit: bool,
    /// Add an AI co-author line to those commits.
    pub co_author: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkFolder {
    pub path: String,
    /// Whether AIs may change files there.
    #[serde(default)]
    pub edits: bool,
}
fn default_depth()->usize{3}

/// Who leads a team chat and how closely.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Team {
    /// Use Ponytail for implementation, planning and review.
    pub ponytail: bool,
    #[serde(skip)]
    pub intensity: String,
    pub head: Option<String>,
    /// A stronger model the head may consult.
    pub advisor: Option<String>,
    /// Whether the head checks specialists' work before answering.
    pub head_reviews: bool,
    /// How many times the head may send work back.
    pub follow_ups: usize,
    /// Role to the AI used first for it, when several share the role.
    pub preferred: BTreeMap<String, String>,
    /// The user's own stages of work, drawn as a chart. Without one, the head decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<crate::team::flow::Flow>,
    /// Set for one request when an older assistant names its own coordinator.
    #[serde(skip)]
    pub leader: Option<String>,
}
impl Default for Team {
    fn default() -> Self {
        Self { ponytail: true, intensity: String::new(), head: None, advisor: None, head_reviews: true, follow_ups: 2, preferred: BTreeMap::new(), flow: None, leader: None }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSpec {
    pub id: String,
    pub agent: String,
    pub objective: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status { Pending, Running, Complete, Failed, Blocked }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    #[serde(flatten)]
    pub spec: TaskSpec,
    pub status: Status,
    pub output: Option<String>,
    #[serde(default)]
    pub depth: usize,
    #[serde(default)]
    pub workspace: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub assistant: String,
    pub objective: String,
    pub tasks: Vec<Task>,
}

#[test]
fn ponytail_defaults_on_and_respects_opt_out() {
    let mut team: Team = serde_json::from_str(r#"{"head":"sol"}"#).unwrap();
    assert!(team.ponytail);
    team.ponytail = false;
    let saved = serde_json::to_value(team).unwrap();
    assert!(!serde_json::from_value::<Team>(saved).unwrap().ponytail);
}
