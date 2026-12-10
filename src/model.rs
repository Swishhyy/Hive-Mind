use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provider {
    Ollama { endpoint: String, model: String },
    OpenAiCompatible { endpoint: String, model: String, api_key_env: Option<String> },
    McpTool { server: crate::mcp::Server, tool: String },
    Command { program: String, args: Vec<String> },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub role: String,
    pub rules: String,
    pub provider: Provider,
    pub concurrency: usize,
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
}
fn default_depth()->usize{3}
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
