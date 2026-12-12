//! Finds command-line tools on the Hive-Mind server host and explains why one cannot be used.
//!
//! npm installs expose a `.cmd` shim on Windows, while `std::process::Command` only finds
//! `.exe` files by bare name. Tools are located here first, and npm shims are unwrapped so
//! their target starts without a shell and multi-line prompt arguments arrive intact.

use std::{
    env, fmt,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

const OVERRIDE_FIELD: &str = "Settings > AI Providers > Edit > More options > Optional executable path override";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    Codex,
    Claude,
    Grok,
    /// Google's Antigravity CLI (`agy`), which replaced Gemini CLI for personal accounts.
    Antigravity,
}

impl Connector {
    /// How the app starts it: the program and its arguments.
    pub fn command(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Codex => ("codex", &["exec", "--skip-git-repo-check", "-"]),
            Self::Claude => ("claude", &["-p"]),
            Self::Grok => ("grok", &["-p", "{prompt}", "--tools", "read_file,grep,list_dir,web_search,web_fetch"]),
            Self::Antigravity => ("agy", &["-p", "{prompt}"]),
        }
    }

    pub fn identify(program: &str, args: &[String]) -> Option<Self> {
        let file = unquote(program).rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
        let stem = [".exe", ".cmd", ".bat", ".ps1"].iter()
            .find_map(|extension| file.strip_suffix(extension)).unwrap_or(&file);
        match stem {
            "codex" => return Some(Self::Codex),
            "claude" => return Some(Self::Claude),
            "grok" | "grok-build" => return Some(Self::Grok),
            "agy" => return Some(Self::Antigravity),
            _ => {}
        }
        // An override can point at a renamed wrapper; distinctive saved arguments still identify it.
        let has = |value: &str| args.iter().any(|arg| arg == value);
        if args.first().is_some_and(|arg| arg == "exec") && has("--skip-git-repo-check") {
            Some(Self::Codex)
        } else if has("{prompt}") && has("--tools") {
            Some(Self::Grok)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self { Self::Codex => "Codex CLI", Self::Claude => "Claude Code", Self::Grok => "Grok Build", Self::Antigravity => "Antigravity CLI" }
    }

    fn command_name(self) -> &'static str {
        match self { Self::Codex => "codex", Self::Claude => "claude", Self::Grok => "grok", Self::Antigravity => "agy" }
    }

    /// The variable each tool reads to find its sign-in and settings, where a second account
    /// can be given its own folder.
    fn home_variable(self) -> Option<&'static str> {
        match self { Self::Codex => Some("CODEX_HOME"), Self::Claude => Some("CLAUDE_CONFIG_DIR"), Self::Grok | Self::Antigravity => None }
    }

    pub fn login(self) -> &'static str {
        match self { Self::Codex => "codex login", Self::Claude => "claude auth login", Self::Grok => "grok login", Self::Antigravity => "agy" }
    }

    /// The company's own install command.
    fn install_script(self, windows: bool) -> &'static str {
        match (self, windows) {
            (Self::Codex, true) => "irm https://chatgpt.com/codex/install.ps1 | iex",
            (Self::Codex, false) => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            (Self::Claude, true) => "irm https://claude.ai/install.ps1 | iex",
            (Self::Claude, false) => "curl -fsSL https://claude.ai/install.sh | bash",
            (Self::Grok, true) => "irm https://x.ai/cli/unified/install.ps1 | iex",
            (Self::Grok, false) => "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
            (Self::Antigravity, true) => "irm https://antigravity.google/cli/install.ps1 | iex",
            (Self::Antigravity, false) => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        }
    }

    fn install(self) -> String {
        let mut text = self.install_script(cfg!(windows)).to_owned();
        if cfg!(windows) { text.push_str("   (in PowerShell)"); }
        if self == Self::Codex { text.push_str("\n  or: npm install -g @openai/codex"); }
        text
    }

    /// A window that installs the tool. None where Hive Mind cannot open one.
    pub fn install_terminal(self) -> Option<std::process::Command> {
        let script = self.install_script(true);
        let mut command = terminal(script, script)?;
        // Codex's installer otherwise stops to ask questions and offers to start itself.
        command.env("CODEX_NON_INTERACTIVE", "1");
        Some(command)
    }
}

/// A new console window that says what it is about to run, runs it and stays open, so its
/// answer can be read. `shown` and `script` are always Hive Mind's own text. None outside
/// Windows, where there is no one terminal to open.
fn terminal(shown: &str, script: &str) -> Option<std::process::Command> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let windows = env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let mut command = std::process::Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        command.args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-NoExit", "-Command"])
            .arg(format!("Write-Host '> {shown}'; {script}"))
            .creation_flags(0x0000_0010);
        if let Some(home) = env::var_os("USERPROFILE") { command.current_dir(home); }
        Some(command)
    }
    #[cfg(not(windows))]
    {
        let _ = (shown, script);
        None
    }
}

/// Failures the app reports differently from other provider errors.
#[derive(Debug)]
pub enum CliError {
    /// The executable could not be found or started.
    Unavailable(String),
    /// The CLI ran but has no usable sign-in.
    SignedOut(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self { Self::Unavailable(message) | Self::SignedOut(message) => formatter.write_str(message) }
    }
}

impl std::error::Error for CliError {}

/// A located tool and how to start it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Executable {
    /// The file that was located (the shim itself for npm installs).
    pub found: PathBuf,
    program: PathBuf,
    leading: Vec<OsString>,
    /// Points the tool at a separate account's folder.
    account: Option<(&'static str, PathBuf)>,
}

impl Executable {
    fn direct(path: PathBuf) -> Self {
        Self { found: path.clone(), program: path, leading: Vec::new(), account: None }
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.leading);
        if let Some((variable, folder)) = &self.account {
            command.env(variable, folder);
        }
        // The desktop's local server has no console; keep console tools from opening one.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command
    }

    /// A window that runs the tool's own sign-in, for the account this is set to. The person
    /// signs in there; nothing is read back.
    pub fn sign_in_terminal(&self, connector: Connector) -> Option<std::process::Command> {
        // Paths go through variables, so no part of one is read as PowerShell.
        let mut script = String::from("& $env:HIVE_TOOL");
        if !self.leading.is_empty() { script.push_str(" $env:HIVE_TOOL_SCRIPT"); }
        for word in connector.login().split_whitespace().skip(1) {
            script.push(' ');
            script.push_str(word);
        }
        let mut command = terminal(connector.login(), &script)?;
        command.env("HIVE_TOOL", &self.program);
        if let Some(first) = self.leading.first() { command.env("HIVE_TOOL_SCRIPT", first); }
        if let Some((variable, folder)) = &self.account { command.env(variable, folder); }
        Some(command)
    }

    /// Uses a named account. The tool signs in and stores credentials in that folder itself;
    /// Hive-Mind only creates it and never reads it.
    pub fn use_account(&mut self, connector: Option<Connector>, account: &str) -> anyhow::Result<()> {
        let (connector, variable) = connector.and_then(|known| Some((known, known.home_variable()?)))
            .ok_or_else(|| anyhow::anyhow!("Second accounts work only with Codex CLI and Claude Code"))?;
        let folder = account_folder(connector, account)?;
        std::fs::create_dir_all(&folder)?;
        self.account = Some((variable, folder));
        Ok(())
    }
}

/// Whether a model name is safe to put on a command line.
pub fn model_name_ok(model: &str) -> bool {
    !model.is_empty() && !model.starts_with('-') && model.len() <= 100
        && model.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/[]".contains(c))
}

/// The tool's arguments with the chosen model, replacing any model already named in them.
pub fn model_args(connector: Option<Connector>, args: &[String], model: &str) -> anyhow::Result<Vec<String>> {
    let connector = connector.ok_or_else(|| anyhow::anyhow!("Choosing a model works only with Codex CLI, Claude Code, Grok Build and Antigravity CLI"))?;
    if !model_name_ok(model) {
        anyhow::bail!("That model name has characters a model name cannot have");
    }
    let mut kept = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "-m" || arg == "--model" { rest.next(); }
        else if !arg.starts_with("--model=") { kept.push(arg.clone()); }
    }
    let flag = if matches!(connector, Connector::Claude | Connector::Antigravity) { "--model" } else { "-m" };
    // Codex takes the option after `exec`; its last argument says where the prompt comes from.
    let at = match connector {
        Connector::Codex => usize::from(kept.first().is_some_and(|first| first == "exec")),
        _ => kept.len(),
    };
    kept.splice(at..at, [flag.to_owned(), model.to_owned()]);
    Ok(kept)
}

/// Removes `flag value` and `flag=value` for each flag, and any lone switch named.
fn without(args: &[String], flags: &[&str], switches: &[&str]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if flags.contains(&arg.as_str()) { rest.next(); }
        else if !switches.contains(&arg.as_str())
            && !flags.iter().any(|flag| arg.strip_prefix(flag).is_some_and(|tail| tail.starts_with('='))) {
            kept.push(arg.clone());
        }
    }
    kept
}

/// The arguments without any output format a saved adapter asked for.
pub fn without_output_format(args: &[String]) -> Vec<String> {
    without(args, &["--output-format"], &["--verbose"])
}

/// Codex takes options after `exec`; other tools take them at the end.
fn add_options(connector: Connector, args: &mut Vec<String>, options: &[&str]) {
    let at = match connector {
        Connector::Codex => usize::from(args.first().is_some_and(|first| first == "exec")),
        _ => args.len(),
    };
    args.splice(at..at, options.iter().map(|option| (*option).to_owned()));
}

/// Hands Codex the attached pictures.
pub fn picture_args(connector: Option<Connector>, args: &[String], attached: &[crate::attachments::Attached]) -> Vec<String> {
    let mut kept = args.to_vec();
    if connector == Some(Connector::Codex) {
        let options: Vec<String> = attached.iter().filter(|file| file.picture)
            .map(|file| format!("--image={}", file.path.display())).collect();
        add_options(Connector::Codex, &mut kept, &options.iter().map(String::as_str).collect::<Vec<_>>());
    }
    kept
}

/// Lets Claude Code open the folder holding the attached pictures, and nothing else beyond what
/// it already may. The option takes several values, so it goes first, with a flag after it.
pub fn picture_folder_args(connector: Option<Connector>, args: &[String], attached: &[crate::attachments::Attached]) -> Vec<String> {
    let folder = attached.iter().find(|file| file.picture).and_then(|file| file.path.parent());
    match folder {
        Some(folder) if connector == Some(Connector::Claude) =>
            ["--add-dir".to_owned(), folder.display().to_string()].into_iter().chain(args.iter().cloned()).collect(),
        _ => args.to_vec(),
    }
}

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// Sets how hard Codex or Claude Code thinks. Always passed, so a tool's own setting cannot
/// put an AI above the level chosen for it.
pub fn effort_args(connector: Option<Connector>, args: &[String], effort: Option<&str>) -> anyhow::Result<Vec<String>> {
    let effort = effort.unwrap_or("medium");
    if !EFFORTS.contains(&effort) {
        anyhow::bail!("Effort is one of {}", EFFORTS.join(", "));
    }
    Ok(match connector {
        Some(Connector::Claude) => {
            let mut kept = without(args, &["--effort"], &[]);
            add_options(Connector::Claude, &mut kept, &["--effort", effort]);
            kept
        }
        Some(Connector::Codex) => {
            let mut kept = args.to_vec();
            // Drop an effort given as a config override, with the `-c` before it.
            while let Some(at) = kept.iter().position(|arg| arg.starts_with("model_reasoning_effort=")) {
                kept.remove(at);
                if at > 0 && matches!(kept[at - 1].as_str(), "-c" | "--config") { kept.remove(at - 1); }
            }
            add_options(Connector::Codex, &mut kept, &["-c", &format!("model_reasoning_effort={effort}")]);
            kept
        }
        _ => args.to_vec(),
    })
}

/// What the tool may do in the user's folder, replacing any permission already stored.
/// Grok keeps its saved list of reading tools either way.
pub fn access_args(connector: Connector, args: &[String], edits: bool) -> Vec<String> {
    let mut kept = match connector {
        Connector::Codex => without(args, &["-s", "--sandbox"],
            &["--full-auto", "--approve-for-me", "--dangerously-bypass-approvals-and-sandbox"]),
        Connector::Claude => without(args, &["--permission-mode", "--disallowedTools", "--disallowed-tools"],
            &["--dangerously-skip-permissions", "--allow-dangerously-skip-permissions"]),
        Connector::Grok => return args.to_vec(),
        Connector::Antigravity => without(args, &["--mode"], &["--dangerously-skip-permissions"]),
    };
    let options: &[&str] = match (connector, edits) {
        // Antigravity has no read-only mode, so without permission to edit it is not given the
        // folder at all (see `sees_files`). This mode still refuses to run shell commands.
        (Connector::Antigravity, _) => &["--mode", "accept-edits"],
        (Connector::Codex, true) => &["-s", "workspace-write", "-c", r#"commit_attribution="""#],
        (Connector::Codex, false) => &["-s", "read-only"],
        (_, true) => &["--permission-mode", "acceptEdits", "--settings",
            r#"{"includeCoAuthoredBy":false,"attribution":{"commit":"","pr":""}}"#],
        // Kept last, because this option accepts a list.
        (_, false) => &["--disallowedTools", "Edit,Write,NotebookEdit,Bash,PowerShell"],
    };
    add_options(connector, &mut kept, options);
    kept
}

/// Hands an AI its MCP servers and lets it use their tools without asking, since nobody is
/// there to answer. Only Claude Code and Codex CLI accept them this way; others are left as
/// they were. `file` is where Claude Code's copy of the list is written.
pub fn tool_args(connector: Option<Connector>, args: &[String], servers: &[(String, crate::mcp::Server)], file: &Path)
    -> anyhow::Result<Vec<String>> {
    let mut args = args.to_vec();
    if servers.is_empty() { return Ok(args); }
    match connector {
        Some(Connector::Claude) => {
            let mut list = serde_json::Map::new();
            for (name, server) in servers {
                let server = server.expanded();
                let entry = match &server.url {
                    Some(url) => serde_json::json!({"type": if server.sse { "sse" } else { "http" }, "url": url, "headers": server.headers}),
                    None => serde_json::json!({"command": server.program, "args": server.args, "env": server.env}),
                };
                list.insert(name.clone(), entry);
            }
            if let Some(folder) = file.parent() { std::fs::create_dir_all(folder)?; }
            std::fs::write(file, serde_json::to_vec_pretty(&serde_json::json!({"mcpServers": list}))?)?;
            let allowed = servers.iter().map(|(name, _)| format!("mcp__{name}")).collect::<Vec<_>>().join(",");
            add_options(Connector::Claude, &mut args, &["--mcp-config", &file.display().to_string(), "--allowedTools", &allowed]);
        }
        Some(Connector::Codex) => {
            // Values are written as JSON, which TOML reads the same way for text and lists.
            let text = |value: &str| serde_json::Value::from(value).to_string();
            let table = |pairs: &std::collections::BTreeMap<String, String>| format!("{{{}}}",
                pairs.iter().map(|(name, value)| format!("{}={}", text(name), text(value))).collect::<Vec<_>>().join(","));
            let mut options = Vec::new();
            for (name, server) in servers {
                let server = server.expanded();
                // Codex has no support for the older streaming style.
                if server.sse { continue; }
                let mut set = |key: &str, value: String| {
                    options.push("-c".to_owned());
                    options.push(format!("mcp_servers.{name}.{key}={value}"));
                };
                match &server.url {
                    Some(url) => {
                        set("url", text(url));
                        if !server.headers.is_empty() { set("http_headers", table(&server.headers)); }
                    }
                    None => {
                        set("command", text(&server.program));
                        set("args", serde_json::json!(server.args).to_string());
                        if !server.env.is_empty() { set("env", table(&server.env)); }
                    }
                }
                set("default_tools_approval_mode", text("approve"));
                set("startup_timeout_sec", "30".into());
                set("tool_timeout_sec", "600".into());
            }
            add_options(Connector::Codex, &mut args, &options.iter().map(String::as_str).collect::<Vec<_>>());
        }
        _ => {}
    }
    Ok(args)
}

/// Whether a tool may be started in the user's folder. One that cannot be limited to reading
/// is only let in when editing is allowed.
pub fn sees_files(connector: Connector, edits: bool) -> bool {
    edits || connector != Connector::Antigravity
}

/// A model's name as people write it. An alias such as `sonnet` follows the newest one,
/// so it is not given a version number here.
pub fn model_label(model: &str) -> String {
    let title = |word: &str| {
        let mut letters = word.chars();
        letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
    };
    if ["fable", "opus", "sonnet", "haiku"].contains(&model) {
        return format!("{} (latest)", title(model));
    }
    if let Some(rest) = model.strip_prefix("claude-") {
        let mut parts = rest.split('-');
        if let Some(family) = parts.next() {
            // A trailing date is not part of the version.
            let version: Vec<&str> = parts.take_while(|part| part.len() < 4 && part.chars().all(|c| c.is_ascii_digit())).collect();
            if !version.is_empty() {
                return format!("{} {}", title(family), version.join("."));
            }
        }
    }
    match model.strip_prefix("gpt-") {
        Some(rest) => format!("GPT-{}", rest.split('-').map(title).collect::<Vec<_>>().join("-")),
        None => model.to_owned(),
    }
}

/// How much of one usage window is spent.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Window {
    pub used_percent: f64,
    pub window_minutes: u64,
    /// Seconds since 1970.
    pub resets_at: u64,
    /// What to call it, for a tool that does not say how long the window is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Set when the window is for one model only, such as "Fable".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// What to call a usage window: the tool's own name for it, or its length.
pub fn window_label(label: Option<&str>, minutes: u64) -> String {
    match (label, minutes) {
        (Some(label), _) => label.to_owned(),
        (None, 0) => "Limit".to_owned(),
        (None, 10080) => "Weekly".to_owned(),
        (None, 1440) => "Daily".to_owned(),
        (None, minutes) if minutes % 1440 == 0 => format!("{}-day", minutes / 1440),
        (None, minutes) => format!("{}-hour", minutes / 60),
    }
}

fn windows(reply: &serde_json::Value) -> Vec<Window> {
    ["primary", "secondary"].iter().filter_map(|name| {
        let window = &reply["result"]["rateLimits"][*name];
        Some(Window {
            used_percent: window["usedPercent"].as_f64()?,
            window_minutes: window["windowDurationMins"].as_u64()?,
            resets_at: window["resetsAt"].as_u64().unwrap_or(0),
            label: None, model: None,
        })
    }).collect()
}

/// What Claude Code's streamed output says: the reply, the model that ran and the account's
/// usage windows, which it reports with each answer.
#[derive(Debug, Default, PartialEq)]
pub struct ClaudeReply {
    pub text: String,
    pub failed: bool,
    pub model: Option<String>,
    pub windows: Vec<Window>,
}

/// None if the output is not Claude Code's stream, such as from a wrapper that prints text.
pub fn read_claude_stream(output: &str, asked: &str) -> Option<ClaudeReply> {
    let mut reply = ClaudeReply::default();
    let mut finished = false;
    let mut started = None;
    for event in output.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()) {
        match event["type"].as_str() {
            Some("rate_limit_event") => {
                let windows = &event["rate_limit_info"]["unifiedWindows"];
                reply.windows = [("five_hour", 300), ("seven_day", 10080)].iter().filter_map(|(name, minutes)| {
                    let window = &windows[*name];
                    Some(Window {
                        used_percent: window["utilization"].as_f64()? * 100.0,
                        window_minutes: *minutes,
                        resets_at: window["resetsAt"].as_u64().unwrap_or(0),
                        label: None, model: None,
                    })
                }).collect();
            }
            Some("system") if event["subtype"] == "init" => started = event["model"].as_str().map(str::to_owned),
            Some("result") => {
                crate::activity::usage(&event);
                finished = true;
                reply.text = event["result"].as_str().unwrap_or_default().to_owned();
                reply.failed = event["is_error"] == true;
                // Claude Code may also use a small helper model, so prefer the family asked for.
                let family = ["fable", "opus", "sonnet", "haiku"].into_iter().find(|family| asked.contains(family));
                reply.model = event["modelUsage"].as_object().and_then(|used| used.iter()
                    .max_by_key(|(name, spent)| (family.is_some_and(|f| name.contains(f)), spent["outputTokens"].as_u64().unwrap_or(0)))
                    .map(|(name, _)| name.clone()));
            }
            _ => {}
        }
    }
    if started.is_some() { reply.model = started; }
    finished.then_some(reply)
}

/// A short, plain line for something in Claude Code's stream worth showing while it works.
/// File names only: never a command or a full path.
pub fn claude_activity(line: &str) -> Option<String> {
    let event: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if event["type"] == "system" && event["subtype"] == "init" {
        return Some("Reading your message".into());
    }
    // A tool's result coming back means the model is working on it.
    if event["type"] == "user" { return Some("Thinking".into()); }
    if event["type"] != "assistant" { return None; }
    event["message"]["content"].as_array()?.iter().rev().find_map(|part| {
        let input = &part["input"];
        let file = || input["file_path"].as_str().or_else(|| input["notebook_path"].as_str())
            .and_then(|path| path.rsplit(['/', '\\']).next()).filter(|name| !name.is_empty()).unwrap_or("a file");
        Some(match (part["type"].as_str()?, part["name"].as_str().unwrap_or_default()) {
            ("thinking", _) => "Thinking".into(),
            ("text", _) => "Writing".into(),
            ("server_tool_use", "advisor") => "Asking its advisor".into(),
            ("server_tool_use", _) | ("tool_use", "WebSearch") => "Searching the web".into(),
            ("tool_use", "WebFetch") => "Reading a web page".into(),
            ("tool_use", "Read") => format!("Reading {}", file()),
            ("tool_use", "Edit" | "MultiEdit" | "NotebookEdit") => format!("Editing {}", file()),
            ("tool_use", "Write") => format!("Writing {}", file()),
            ("tool_use", "Grep") => "Searching the files".into(),
            ("tool_use", "Glob" | "LS") => "Looking through the folder".into(),
            ("tool_use", "Bash" | "PowerShell") => "Running a command".into(),
            ("tool_use", "Task" | "Agent") => "Starting a helper".into(),
            ("tool_use", "TodoWrite") => "Planning the steps".into(),
            ("tool_use", name) => match name.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
                Some((server, _)) => format!("Using the {server} tools"),
                None => "Using a tool".into(),
            },
            _ => return None,
        })
    })
}

/// Where the latest usage Claude Code reported is kept, by account ("" for the usual one).
const CLAUDE_USAGE: &str = ".hive/claude-usage.json";

pub fn claude_usage(root: &Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read(root.join(CLAUDE_USAGE)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Notes the usage that came with a reply. Only percentages and reset times are kept.
pub fn record_claude_usage(root: &Path, account: Option<&str>, windows: &[Window]) {
    if windows.is_empty() || !root.join(".hive").is_dir() { return; }
    let now = crate::usage::now();
    let mut all = claude_usage(root);
    all.insert(account.unwrap_or_default().to_owned(), serde_json::json!({"at": now, "windows": windows}));
    if let Ok(bytes) = serde_json::to_vec_pretty(&all) {
        let _ = std::fs::write(root.join(CLAUDE_USAGE), bytes);
    }
}

/// Said wherever Claude cannot be used, so nobody installs it only to find out.
pub const CLAUDE_NEEDS_PAID: &str = "Claude Code needs a paid Claude plan (Pro or higher) or an API key. \
The free plan does not include it.";

/// The plan a claude.ai sign-in reports. Nothing else in the status is kept.
fn plan_in(status: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(status).ok()?;
    if value["loggedIn"] != true || value["authMethod"] != "claude.ai" { return None; }
    value["subscriptionType"].as_str().map(str::to_ascii_lowercase)
}

/// Asks Claude Code which plan it is signed in with, without sending a prompt. None when it
/// does not say, which also happens for some paid accounts.
pub async fn claude_plan(executable: &Executable, cwd: &Path) -> Option<String> {
    let mut command = executable.command();
    command.args(["auth", "status"]).current_dir(cwd).stdin(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(20), command.output()).await.ok()?.ok()?;
    plan_in(&String::from_utf8_lossy(&output.stdout))
}

/// Who a tool says it is signed in as. The email is hidden as it is read, so the full
/// address is never kept, logged or sent on.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Account {
    /// "in", "out", or "unknown" when the tool cannot say.
    pub state: &'static str,
    pub email: Option<String>,
    pub plan: Option<String>,
}

/// Enough of an address to recognise it, and no more.
pub fn mask_email(email: &str) -> Option<String> {
    let (name, domain) = email.split_once('@')?;
    let (host, ending) = domain.rsplit_once('.')?;
    let start = |text: &str, count: usize| text.chars().take(count).collect::<String>();
    (!name.is_empty() && !host.is_empty()).then(|| format!("{}•••@{}•••.{ending}", start(name, 2), start(host, 1)))
}

fn account_of(signed_in: Option<bool>, email: &serde_json::Value, plan: &serde_json::Value) -> Account {
    let state = match signed_in { Some(true) => "in", Some(false) => "out", None => "unknown" };
    Account {
        state,
        email: email.as_str().filter(|_| state == "in").and_then(mask_email),
        plan: plan.as_str().filter(|plan| state == "in" && !plan.is_empty() && plan.len() <= 30).map(str::to_owned),
    }
}

/// From `claude auth status`.
fn claude_account(status: &str) -> Account {
    let value: serde_json::Value = serde_json::from_str(status.trim()).unwrap_or_default();
    let mut account = account_of(value["loggedIn"].as_bool(), &value["email"], &value["subscriptionType"]);
    if account.state == "in" && value["authMethod"] != "claude.ai" { account.plan = Some("API key".into()); }
    account
}

/// From Codex's `account/read`.
fn codex_account(reply: &serde_json::Value) -> Account {
    let result = &reply["result"];
    let account = &result["account"];
    let signed_in = if account.is_object() { Some(true) }
        else { result["requiresOpenaiAuth"].as_bool().filter(|needed| *needed).map(|_| false) };
    account_of(signed_in, &account["email"], &account["planType"])
}

/// From `grok whoami --format json`.
fn grok_account(output: &str) -> Account {
    let value: serde_json::Value = serde_json::from_str(output.trim()).unwrap_or_default();
    account_of(value["isAuthenticated"].as_bool(), &value["userInfo"]["email"], &value["plan"])
}

/// Asks a tool who it is signed in as, and its usage where it says so without a prompt.
/// Antigravity has no command that says who, so its state stays unknown.
pub async fn account(connector: Connector, executable: &Executable, cwd: &Path) -> (Account, Option<Vec<Window>>) {
    let unknown = || account_of(None, &serde_json::Value::Null, &serde_json::Value::Null);
    match connector {
        Connector::Claude => {
            // Signed out exits with an error but still says so.
            let mut command = executable.command();
            command.args(["auth", "status"]).current_dir(cwd).stdin(Stdio::null()).kill_on_drop(true);
            let (output, report) = tokio::join!(tokio::time::timeout(Duration::from_secs(20), command.output()),
                claude_report(executable, cwd));
            let account = output.ok().and_then(Result::ok)
                .map_or_else(unknown, |output| claude_account(&String::from_utf8_lossy(&output.stdout)));
            (account, report.and_then(|report| report.windows))
        }
        Connector::Codex => match codex_report(executable, cwd).await {
            Some(report) => (report.account.unwrap_or_else(unknown), report.windows),
            None => (unknown(), None),
        },
        Connector::Grok => {
            let account = printed(executable, cwd, &["whoami", "--format", "json"]).await
                .map_or_else(unknown, |output| grok_account(&output));
            (account, grok_usage(executable, cwd).await)
        }
        Connector::Antigravity => (unknown(), None),
    }
}

/// What Claude Code can say about the sign-in without asking a model.
pub struct ClaudeReport {
    pub windows: Option<Vec<Window>>,
    /// (the model setting, the version it runs). The empty setting is the default.
    pub models: Vec<(String, String)>,
}

/// Asks Claude Code's control channel for the plan's usage, including limits on single models,
/// and for the version behind each model choice. No message is sent, so it costs nothing.
pub async fn claude_report(executable: &Executable, cwd: &Path) -> Option<ClaudeReport> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut child = executable.command()
        .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
            "--strict-mcp-config", "--no-session-persistence"])
        .current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .kill_on_drop(true).spawn().ok()?;
    let tree = Tree::watch(&child);
    let mut input = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let found = tokio::time::timeout(Duration::from_secs(20), async {
        let ask = concat!(
            r#"{"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}"#, "\n",
            r#"{"type":"control_request","request_id":"usage","request":{"subtype":"get_usage","skip_behaviors":true}}"#, "\n");
        input.write_all(ask.as_bytes()).await.ok()?;
        let (mut models, mut windows) = (None, None);
        while models.is_none() || windows.is_none() {
            let Ok(Some(line)) = lines.next_line().await else { break };
            let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if event["type"] != "control_response" { continue; }
            let response = &event["response"];
            match response["request_id"].as_str() {
                Some("models") => models = Some(claude_models(&response["response"])),
                Some("usage") => windows = Some(claude_windows(&response["response"])),
                _ => {}
            }
        }
        Some((models, windows))
    }).await.ok().flatten();
    drop(input);
    if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_ok() {
        tree.finished();
    }
    let (models, windows) = found?;
    let report = ClaudeReport { windows: windows.filter(|windows| !windows.is_empty()), models: models.unwrap_or_default() };
    (report.windows.is_some() || !report.models.is_empty()).then_some(report)
}

fn claude_windows(response: &serde_json::Value) -> Vec<Window> {
    let limits = &response["rate_limits"];
    let window = |value: &serde_json::Value, minutes: u64, model: Option<&str>| Some(Window {
        used_percent: value["utilization"].as_f64()?,
        window_minutes: minutes,
        resets_at: time_in(&value["resets_at"]),
        label: model.map(|model| format!("{model} weekly")),
        model: model.map(str::to_owned),
    });
    let plan = [("five_hour", 300), ("seven_day", 10080)].into_iter()
        .filter_map(|(name, minutes)| window(&limits[name], minutes, None));
    let single = limits["model_scoped"].as_array().into_iter().flatten()
        .filter_map(|value| window(value, 10080, Some(value["display_name"].as_str()?)));
    plan.chain(single).collect()
}

fn claude_models(response: &serde_json::Value) -> Vec<(String, String)> {
    response["models"].as_array().into_iter().flatten().filter_map(|model| {
        let asked = match model["value"].as_str()? { "default" => "", other => other };
        Some((asked.to_owned(), model["resolvedModel"].as_str()?.to_owned()))
    }).collect()
}

/// Asks Codex's own app server for the sign-in's usage. Nothing is sent to a model, and only
/// the percentages and reset times are kept. None if Codex cannot say.
pub async fn codex_usage(executable: &Executable, cwd: &Path) -> (Option<Vec<Window>>, Option<String>) {
    codex_report(executable, cwd).await.map_or((None, None), |report| (report.windows, report.model))
}

struct CodexReport {
    account: Option<Account>,
    windows: Option<Vec<Window>>,
    /// The model it uses when none is chosen.
    model: Option<String>,
}

/// The model Grok Build uses when none is chosen.
pub async fn grok_default(executable: &Executable, cwd: &Path) -> Option<String> {
    default_model(&printed(executable, cwd, &["models"]).await?)
}

fn default_model(listed: &str) -> Option<String> {
    listed.lines().find_map(|line| line.trim().strip_prefix("Default model:"))
        .map(|model| model.trim().to_owned()).filter(|model| !model.is_empty())
}

/// One visit to Codex's app server for the account, its usage and its default model.
async fn codex_report(executable: &Executable, cwd: &Path) -> Option<CodexReport> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut child = executable.command().arg("app-server").current_dir(cwd)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().ok()?;
    let tree = Tree::watch(&child);
    let mut input = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let found = tokio::time::timeout(Duration::from_secs(15), async {
        let start = concat!(
            r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"hive-mind","title":"Hive-Mind","version":"0.1.0"}}}"#, "\n",
            r#"{"method":"initialized"}"#, "\n", r#"{"id":2,"method":"account/rateLimits/read"}"#, "\n",
            r#"{"id":3,"method":"account/read","params":{}}"#, "\n",
            r#"{"id":4,"method":"config/read","params":{}}"#, "\n");
        input.write_all(start.as_bytes()).await.ok()?;
        let (mut used, mut account, mut model) = (None, None, None);
        while used.is_none() || account.is_none() || model.is_none() {
            let Ok(Some(line)) = lines.next_line().await else { break };
            let Ok(reply) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if reply["id"] == 2 { used = Some(windows(&reply)); }
            if reply["id"] == 3 { account = Some(codex_account(&reply)); }
            if reply["id"] == 4 { model = Some(reply["result"]["config"]["model"].as_str().map(str::to_owned)); }
        }
        Some((account, used, model.flatten()))
    }).await.ok().flatten();
    // Closing its input ends it; if it lingers, the tree is ended.
    drop(input);
    if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_ok() {
        tree.finished();
    }
    let (account, used, model) = found?;
    let windows = used.filter(|windows| !windows.is_empty());
    (account.is_some() || windows.is_some() || model.is_some()).then_some(CodexReport { account, windows, model })
}

/// Runs a tool's own read-only command and returns what it printed. None if it fails or is
/// too slow, and then everything it started is ended.
async fn printed(executable: &Executable, cwd: &Path, args: &[&str]) -> Option<String> {
    let mut command = executable.command();
    command.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .kill_on_drop(true);
    let child = command.spawn().ok()?;
    let tree = Tree::watch(&child);
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output()).await.ok()?.ok()?;
    tree.finished();
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Seconds since 1970 for a time such as "2026-12-17T04:07:00Z" or one with "+01:00".
fn unix_time(text: &str) -> Option<u64> {
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) { return None; }
    // Days since 1970, counting years from March so that leap days come last.
    let year = if month <= 2 { year - 1 } else { year };
    let in_era = year.rem_euclid(400);
    let in_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year.div_euclid(400) * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + in_year - 719_468;
    let rest = text.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest.chars().next() {
        Some('Z') => 0,
        Some(sign @ ('+' | '-')) => {
            let part = |from: usize, to: usize| rest.get(from..to)?.parse::<i64>().ok();
            let seconds = part(1, 3)? * 3600 + part(4, 6)? * 60;
            if sign == '+' { seconds } else { -seconds }
        }
        _ => return None,
    };
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - offset).ok()
}

/// A time given as text or as seconds since 1970. 0 if it is neither.
fn time_in(value: &serde_json::Value) -> u64 {
    value.as_u64().or_else(|| value.as_str().and_then(unix_time)).unwrap_or(0)
}

/// What `grok usage --json` says about the plan. It names no window for the free plan, so that
/// one is called the plan limit instead of guessing.
fn grok_windows(output: &str) -> Option<Vec<Window>> {
    let reply: serde_json::Value = serde_json::from_str(output.trim()).ok()?;
    let period = reply["period"].as_str().or_else(|| reply["period"]["type"].as_str()).unwrap_or_default()
        .to_ascii_lowercase();
    let window_minutes = if period.contains("week") { 10080 }
        else if period.contains("dai") || period.contains("day") { 1440 }
        else { 0 };
    let label = (window_minutes == 0).then(|| match reply["plan"].as_str() {
        Some(plan) if !plan.is_empty() && plan.len() <= 30 => format!("{plan} plan limit"),
        _ => "Plan limit".to_owned(),
    });
    Some(vec![Window {
        used_percent: reply["usedPercent"].as_f64()?,
        window_minutes,
        resets_at: time_in(&reply["resetsAt"]),
        label,
        model: None,
    }])
}

/// Asks Grok Build for the plan's usage. Nothing is sent to a model.
pub async fn grok_usage(executable: &Executable, cwd: &Path) -> Option<Vec<Window>> {
    grok_windows(&printed(executable, cwd, &["usage", "--json"]).await?)
}

/// Every limit in Antigravity's answer, with the name of the group it sits in. Only a field
/// that says it is what remains, or what is used, is read as such.
fn limits(value: &serde_json::Value, group: &str, found: &mut Vec<(String, Window)>) {
    match value {
        serde_json::Value::Array(items) => for item in items { limits(item, group, found) },
        serde_json::Value::Object(map) => {
            let text = |keys: &[&str]| keys.iter().find_map(|key| map.get(*key)?.as_str());
            let number = |keys: &[&str]| keys.iter().find_map(|key| map.get(*key)?.as_f64());
            let used = number(&["remaining_fraction", "remainingFraction"]).map(|left| (1.0 - left) * 100.0)
                .or_else(|| number(&["used_fraction", "usedFraction"]).map(|used| used * 100.0));
            let name = text(&["display_name", "displayName", "label", "name"]);
            if let Some(used) = used {
                let said = ["window", "kind", "label", "display_name", "displayName", "name", "id"].iter()
                    .filter_map(|key| map.get(*key)?.as_str()).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                let window_minutes = if said.contains("week") { 10080 }
                    else if ["5-hour", "5 hour", "five hour", "five-hour", "five_hour", "5h"].iter().any(|word| said.contains(word)) { 300 }
                    else if said.contains("daily") { 1440 }
                    else { 0 };
                let reset = ["reset_time", "resetTime", "resets_at", "resetsAt", "resetAt"].iter()
                    .find_map(|key| map.get(*key)).map_or(0, time_in);
                found.push((group.to_owned(), Window {
                    used_percent: used.clamp(0.0, 100.0),
                    window_minutes,
                    resets_at: reset,
                    label: (window_minutes == 0).then(|| name.unwrap_or("Limit").chars().take(40).collect()),
                    model: None,
                }));
                return;
            }
            let group = name.unwrap_or(group);
            for inner in map.values() { limits(inner, group, found) }
        }
        _ => {}
    }
}

/// The limits that apply to the model an AI uses. Antigravity keeps one set for Gemini models
/// and another for the Claude and GPT models it also offers.
fn antigravity_windows(output: &str, model: &str) -> Option<Vec<Window>> {
    let reply: serde_json::Value = serde_json::from_str(output.trim()).ok()?;
    let mut found = Vec::new();
    limits(&reply, "", &mut found);
    let model = model.to_ascii_lowercase();
    let wanted = if model.contains("claude") || model.contains("gpt") { "claude" } else { "gemini" };
    if found.iter().any(|(group, _)| group.to_ascii_lowercase().contains(wanted)) {
        found.retain(|(group, _)| group.to_ascii_lowercase().contains(wanted));
    }
    let mut windows: Vec<Window> = found.into_iter().map(|(_, window)| window).collect();
    windows.sort_by_key(|window| window.window_minutes);
    (!windows.is_empty()).then_some(windows)
}

/// Whether `agy --version` names a release that has the `usage` command. An older one may read
/// the word as a prompt and spend the plan answering it.
fn has_usage_command(version: &str) -> bool {
    let Some(found) = version.split_whitespace().find(|word| word.split('.').count() >= 3) else { return false };
    let parts: Vec<u32> = found.trim_start_matches('v').split('.').take(3)
        .filter_map(|part| part.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()).collect();
    parts.len() == 3 && parts >= vec![1, 5, 22]
}

/// Asks Antigravity for the Google plan's usage. Nothing is sent to a model.
pub async fn antigravity_usage(executable: &Executable, cwd: &Path, model: &str) -> Option<Vec<Window>> {
    if !has_usage_command(&printed(executable, cwd, &["--version"]).await?) { return None; }
    antigravity_windows(&printed(executable, cwd, &["usage", "--json"]).await?, model)
}

/// The models Codex offers this sign-in, as (name to pass, name to show), from its own
/// `debug models` command. Empty if it cannot say.
pub async fn codex_models(cwd: &Path) -> Vec<(String, String)> {
    let Ok(executable) = resolve("codex", &[], cwd) else { return Vec::new() };
    let mut command = executable.command();
    command.args(["debug", "models"]).current_dir(cwd).stdin(Stdio::null()).kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(15), command.output()).await else { return Vec::new() };
    listed_models(&output.stdout)
}

fn listed_models(output: &[u8]) -> Vec<(String, String)> {
    let Ok(catalog) = serde_json::from_slice::<serde_json::Value>(output) else { return Vec::new() };
    let mut listed: Vec<(u64, String, String)> = catalog["models"].as_array().into_iter().flatten()
        .filter(|model| model["visibility"] == "list")
        .filter_map(|model| {
            let id = model["slug"].as_str()?;
            let name = model["display_name"].as_str().unwrap_or(id);
            Some((model["priority"].as_u64().unwrap_or(u64::MAX), id.to_owned(), name.to_owned()))
        }).collect();
    listed.sort();
    listed.into_iter().map(|(_, id, name)| (id, name)).collect()
}

/// Where a named account's sign-in lives on the server, outside any project folder.
fn account_folder(connector: Connector, account: &str) -> anyhow::Result<PathBuf> {
    if !crate::library::valid_id(account) {
        anyhow::bail!("Account names use letters, digits, hyphens, or underscores");
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("The server's home folder is unknown"))?;
    Ok(PathBuf::from(home).join(".hive-mind-accounts").join(account).join(connector.command_name()))
}

/// Kills a tool and everything it started, unless told the tool finished. Codex, for one,
/// is Node launching a second program, which would otherwise keep working after Stop.
pub struct Tree(Option<u32>);

impl Tree {
    pub fn watch(child: &tokio::process::Child) -> Self {
        Self(child.id())
    }

    pub fn finished(mut self) {
        self.0 = None;
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let Some(root) = self.0 else { return };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill").args(["/T", "/F", "/PID", &root.to_string()])
                .creation_flags(0x0800_0000).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        #[cfg(unix)]
        {
            let Ok(table) = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output() else { return };
            let pairs: Vec<(u32, u32)> = String::from_utf8_lossy(&table.stdout).lines().filter_map(|line| {
                let mut fields = line.split_whitespace().map(str::parse);
                Some((fields.next()?.ok()?, fields.next()?.ok()?))
            }).collect();
            let mut tree = vec![root];
            let mut next = 0;
            while next < tree.len() {
                let parent = tree[next];
                tree.extend(pairs.iter().filter(|(_, of)| *of == parent).map(|(pid, _)| *pid));
                next += 1;
            }
            let _ = std::process::Command::new("kill").arg("-KILL").args(tree.iter().map(u32::to_string))
                .stderr(Stdio::null()).status();
        }
    }
}

struct Search {
    path: Vec<PathBuf>,
    /// Official install folders, for a server that started with an older PATH.
    installs: Vec<PathBuf>,
}

impl Search {
    fn current() -> Self {
        let path = env::var_os("PATH").map(|value| env::split_paths(&value).collect()).unwrap_or_default();
        let variable = |name: &str| env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let home = variable(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        let mut installs = Vec::new();
        if cfg!(windows) {
            installs.extend(variable("CODEX_INSTALL_DIR"));
            if let Some(local) = variable("LOCALAPPDATA") {
                installs.push(local.join("Programs").join("OpenAI").join("Codex").join("bin"));
                installs.push(local.join("Microsoft").join("WinGet").join("Links"));
            }
            installs.extend(variable("APPDATA").map(|folder| folder.join("npm")));
            installs.extend(variable("ProgramFiles").map(|folder| folder.join("nodejs")));
            installs.extend(variable("ProgramFiles").map(|folder| folder.join("GitHub CLI")));
        }
        if cfg!(windows) {
            installs.extend(variable("LOCALAPPDATA").map(|local| local.join("agy").join("bin")));
        }
        installs.extend(variable("GROK_HOME").or_else(|| home.as_ref().map(|home| home.join(".grok")))
            .map(|folder| folder.join("bin")));
        if let Some(home) = home {
            installs.push(home.join(".local").join("bin"));
            if !cfg!(windows) { installs.push(home.join(".npm-global").join("bin")); }
        }
        if !cfg!(windows) {
            installs.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
        }
        Self { path, installs }
    }

    fn find(&self, name: &str) -> Option<PathBuf> {
        let known = matches!(name, "node" | "gh") || Connector::identify(name, &[]).is_some();
        let installs: &[PathBuf] = if known { &self.installs } else { &[] };
        // Relative entries could run a file planted in the project folder.
        self.path.iter().chain(installs).filter(|folder| folder.is_absolute())
            .flat_map(|folder| variants(&folder.join(name)))
            .find(|candidate| is_runnable(candidate))
    }
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    ['"', '\''].iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value).trim()
}

fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|value| value.to_str()).map(str::to_ascii_lowercase)
}

/// The files to try for a path. Windows starts only some extensions, and npm also drops an
/// extensionless shell script and a `.ps1` beside its `.cmd` shim.
fn variants(path: &Path) -> Vec<PathBuf> {
    let current = extension(path);
    if !cfg!(windows) || matches!(current.as_deref(), Some("exe" | "cmd" | "bat" | "com")) {
        return vec![path.to_owned()];
    }
    let mut found: Vec<PathBuf> = ["exe", "cmd", "bat"].iter().map(|added| {
        let mut name = path.as_os_str().to_owned();
        name.push(".");
        name.push(added);
        name.into()
    }).collect();
    if current.as_deref() == Some("ps1") {
        found.extend(["exe", "cmd", "bat"].map(|replacement| path.with_extension(replacement)));
    }
    found
}

fn is_runnable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        // Windows app aliases are reparse points that `metadata` cannot follow.
        match path.metadata() {
            Ok(meta) => meta.is_file(),
            Err(_) => path.symlink_metadata().is_ok_and(|meta| !meta.is_dir()),
        }
    }
}

fn is_batch(path: &Path) -> bool {
    cfg!(windows) && matches!(extension(path).as_deref(), Some("cmd" | "bat"))
}

/// Reads the target of an npm or pnpm command shim as `(needs_node, relative_path)`.
/// Anything with extra options or environment setup is left to run as a batch file.
fn shim_target(text: &str) -> Option<(bool, &str)> {
    if text.contains("NODE_PATH") { return None; }
    let line = text.lines().rev().find_map(|line| line.trim().strip_suffix("%*"))?;
    let (before, target) = line.trim_end().strip_suffix('"')?.rsplit_once('"')?;
    let relative = target.strip_prefix("%dp0%").or_else(|| target.strip_prefix("%~dp0"))?
        .trim_start_matches('\\');
    let runner = before.rsplit('&').next().unwrap_or_default().trim();
    match runner {
        "" if relative.to_ascii_lowercase().ends_with(".exe") => Some((false, relative)),
        "\"%_prog%\"" if text.contains("\"_prog=node\"") => Some((true, relative)),
        "node" | "\"%~dp0\\node.exe\"" => Some((true, relative)),
        _ => None,
    }
}

fn label(connector: Option<Connector>, program: &str) -> String {
    connector.map(|known| known.name().to_owned())
        .unwrap_or_else(|| format!("Command adapter `{}`", unquote(program)))
}

/// An extra paragraph for the tools that need one before anyone bothers installing them.
fn requirement(connector: Connector) -> String {
    if connector == Connector::Claude { format!("\n\n{CLAUDE_NEEDS_PAID}") } else { String::new() }
}

fn not_found(connector: Option<Connector>, program: &str) -> CliError {
    let name = label(connector, program);
    let lookup = if cfg!(windows) { "where.exe" } else { "command -v" };
    CliError::Unavailable(match connector {
        Some(known) => format!(
            "{name} was not found on the Hive Mind server.\n\n\
             Install it on the computer that runs the Hive Mind server, as the same OS user:\n  {}\n\
             Then run `{}` there and restart Hive Mind so the server sees the new PATH.\n\n\
             Already installed? Run `{lookup} {}` on that computer, put the full path in {OVERRIDE_FIELD}, \
             then Save and test.{}",
            known.install(), known.login(), known.command_name(), requirement(known)),
        None => format!("{name} was not found on the Hive Mind server. Install it there or configure its full path."),
    })
}

fn bad_override(connector: Option<Connector>, program: &str, path: &Path) -> CliError {
    let hint = if cfg!(windows) { " Use the .exe or .cmd file." } else { "" };
    let install = connector.map(|known| format!("\n\nIf {} is not installed on the server yet:\n  {}", known.name(), known.install()))
        .unwrap_or_default();
    CliError::Unavailable(format!(
        "{}: the configured executable path is not a program the Hive Mind server can run:\n  {}\n\n\
         Check that the file exists on the server.{hint} Fix or clear {OVERRIDE_FIELD}, \
         then Save and test.{install}",
        label(connector, program), path.display()))
}

/// Locates `program` the way the server will run it. `cwd` anchors a relative path.
pub fn resolve(program: &str, args: &[String], cwd: &Path) -> Result<Executable, CliError> {
    resolve_in(program, Connector::identify(program, args), cwd, &Search::current())
}

fn resolve_in(program: &str, connector: Option<Connector>, cwd: &Path, search: &Search)
    -> Result<Executable, CliError> {
    let name = unquote(program);
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        let path = cwd.join(name);
        let found = variants(&path).into_iter().find(|candidate| is_runnable(candidate))
            .ok_or_else(|| bad_override(connector, program, &path))?;
        return unwrap_shim(found, connector, program, search);
    }
    match search.find(name) {
        Some(found) => unwrap_shim(found, connector, program, search),
        None if connector.is_some() || name.is_empty() => Err(not_found(connector, program)),
        // Leave other adapters to the operating system's own lookup.
        None => Ok(Executable::direct(name.into())),
    }
}

fn unwrap_shim(found: PathBuf, connector: Option<Connector>, program: &str, search: &Search)
    -> Result<Executable, CliError> {
    if !is_batch(&found) { return Ok(Executable::direct(found)); }
    let Ok(text) = std::fs::read_to_string(&found) else { return Ok(Executable::direct(found)); };
    let Some((needs_node, relative)) = shim_target(&text) else { return Ok(Executable::direct(found)); };
    let folder = found.parent().unwrap_or(Path::new("."));
    let target = folder.join(relative);
    if !target.is_file() {
        return Err(CliError::Unavailable(format!(
            "{} is only partly installed: {} points to a missing file. Reinstall it on the Hive Mind server.",
            label(connector, program), found.display())));
    }
    if !needs_node {
        return Ok(Executable { found, program: target, leading: Vec::new(), account: None });
    }
    let beside = folder.join("node.exe");
    let node = if is_runnable(&beside) { Some(beside) } else { search.find("node").filter(|path| !is_batch(path)) };
    let node = node.ok_or_else(|| CliError::Unavailable(format!(
        "{} was found ({}) but needs Node.js, which the Hive Mind server cannot find. \
         Install Node.js on the server, then restart Hive Mind.",
        label(connector, program), found.display())))?;
    Ok(Executable { found, program: node, leading: vec![target.into_os_string()], account: None })
}

/// The first matching file for a tool name, for tool discovery.
pub fn find(name: &str) -> Option<PathBuf> {
    Search::current().find(name)
}

pub fn spawn_error(connector: Option<Connector>, program: &str, executable: &Executable,
    error: std::io::Error) -> anyhow::Error {
    let name = label(connector, program);
    let path = executable.found.display();
    match error.kind() {
        std::io::ErrorKind::NotFound => not_found(connector, program).into(),
        std::io::ErrorKind::InvalidInput if is_batch(&executable.found) => anyhow::anyhow!(
            "{name} resolves to a batch file ({path}) that cannot safely receive this prompt as an argument. \
             Point {OVERRIDE_FIELD} at the tool's .exe."),
        _ => CliError::Unavailable(format!("{name} could not be started ({path}): {error}")).into(),
    }
}

/// Asks the official CLI whether a failed run was a sign-in problem. Status output can include
/// account details, so it is only inspected here and never returned.
pub async fn signed_out(connector: Connector, executable: &Executable, cwd: &Path, failure: &str) -> bool {
    let status: &[&str] = match connector {
        Connector::Codex => &["login", "status"],
        Connector::Claude => &["auth", "status"],
        // Neither has a status command, so read the failed run's own message.
        Connector::Antigravity => return failure.to_ascii_lowercase().contains("authentication required"),
        Connector::Grok => {
            let text = failure.to_ascii_lowercase();
            return ["not logged in", "not signed in", "not authenticated", "grok login", "401 unauthorized"]
                .iter().any(|marker| text.contains(marker));
        }
    };
    let mut command = executable.command();
    command.args(status).current_dir(cwd).stdin(Stdio::null()).kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(20), command.output()).await else {
        return false;
    };
    let report: String = [output.stdout, output.stderr].iter()
        .flat_map(|bytes| String::from_utf8_lossy(bytes).to_ascii_lowercase().chars().collect::<Vec<_>>())
        .filter(|character| !character.is_whitespace()).collect();
    match connector {
        Connector::Codex => !output.status.success() && report.contains("notloggedin"),
        _ => report.contains("\"loggedin\":false"),
    }
}

pub fn signed_out_error(connector: Connector, executable: &Executable) -> CliError {
    let login = match &executable.account {
        Some((variable, folder)) if cfg!(windows) => format!("$env:{variable}=\"{}\"; {}", folder.display(), connector.login()),
        Some((variable, folder)) => format!("{variable}=\"{}\" {}", folder.display(), connector.login()),
        None => connector.login().to_owned(),
    };
    CliError::SignedOut(format!(
        "{} is installed on the Hive Mind server ({}) but is not signed in.\n\n\
         On that computer, as the OS user running the server, run:\n  {}\nThen test again. \
         Sign-in stays with the official CLI; Hive Mind does not ask for or store your credentials.{}",
        connector.name(), executable.found.display(), login, requirement(connector)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_shown_with_its_address_mostly_hidden() {
        assert_eq!(mask_email("sample.person@example.org").unwrap(), "sa•••@e•••.org");
        assert_eq!(mask_email("a@b.co").unwrap(), "a•••@b•••.co");
        assert_eq!(mask_email("not an address"), None);
        let claude = claude_account(r#"{"loggedIn":true,"authMethod":"claude.ai","email":"sample@example.org","subscriptionType":"max"}"#);
        assert_eq!(claude, Account { state: "in", email: Some("sa•••@e•••.org".into()), plan: Some("max".into()) });
        assert_eq!(claude_account(r#"{"loggedIn":false}"#).state, "out");
        assert_eq!(claude_account("an error").state, "unknown");
        assert_eq!(claude_account(r#"{"loggedIn":true,"authMethod":"api_key"}"#).plan.unwrap(), "API key");
        let codex = codex_account(&serde_json::json!({"result": {"account": {"email": "sample@example.org", "planType": "plus"}}}));
        assert_eq!((codex.state, codex.plan.as_deref()), ("in", Some("plus")));
        assert_eq!(codex_account(&serde_json::json!({"result": {"account": null, "requiresOpenaiAuth": true}})).state, "out");
        assert_eq!(codex_account(&serde_json::json!({"error": {}})).state, "unknown");
        let grok = grok_account(r#"{"isAuthenticated":true,"userInfo":{"email":"sample@example.org"}}"#);
        assert_eq!(grok.email.as_deref(), Some("sa•••@e•••.org"));
    }

    #[test]
    fn claude_steps_are_short_and_name_no_paths_or_commands() {
        let used = |name: &str, input: serde_json::Value| claude_activity(&serde_json::json!(
            {"type": "assistant", "message": {"content": [{"type": "tool_use", "name": name, "input": input}]}}).to_string());
        assert_eq!(used("Read", serde_json::json!({"file_path": r"C:\Users\someone\project\src\lib.rs"})).unwrap(), "Reading lib.rs");
        assert_eq!(used("Edit", serde_json::json!({"file_path": "/home/someone/app.py"})).unwrap(), "Editing app.py");
        assert_eq!(used("Bash", serde_json::json!({"command": "curl -H 'token: abc' example.com"})).unwrap(), "Running a command");
        assert_eq!(used("mcp__roblox__execute", serde_json::json!({})).unwrap(), "Using the roblox tools");
        let part = |kind: &str| claude_activity(&format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"{kind}","name":"advisor"}}]}}}}"#));
        assert_eq!(part("thinking").unwrap(), "Thinking");
        assert_eq!(part("server_tool_use").unwrap(), "Asking its advisor");
        assert_eq!(claude_activity(r#"{"type":"user","message":{"content":[{"type":"tool_result"}]}}"#).unwrap(), "Thinking");
        assert_eq!(claude_activity(r#"{"type":"result","result":"done"}"#), None);
        assert_eq!(claude_activity("not json"), None);
    }

    const NPM_NODE_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & set PATHEXT=%PATHEXT:;.JS;=;% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";

    #[test]
    fn reads_package_manager_shims() {
        assert_eq!(shim_target(NPM_NODE_SHIM), Some((true, "node_modules\\@openai\\codex\\bin\\codex.js")));
        assert_eq!(shim_target("@ECHO off\r\n\"%dp0%\\bin\\claude.exe\"   %*\r\n"), Some((false, "bin\\claude.exe")));
        assert_eq!(shim_target("  node  \"%~dp0\\..\\cli.js\" %*\r\n"), Some((true, "..\\cli.js")));
        let with_option = NPM_NODE_SHIM.replace("\"%_prog%\"  ", "\"%_prog%\"  --no-warnings ");
        assert_eq!(shim_target(&with_option), None);
        assert_eq!(shim_target("@echo off\r\nmy-tool.exe %*\r\n"), None);
    }

    #[test]
    fn the_chosen_model_replaces_any_other() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        let pick = |connector, given: &[&str], model| model_args(Some(connector), &args(given), model);
        assert_eq!(pick(Connector::Codex, &["exec", "--skip-git-repo-check", "-"], "gpt-x").unwrap(),
            args(&["exec", "-m", "gpt-x", "--skip-git-repo-check", "-"]));
        assert_eq!(pick(Connector::Claude, &["-p", "--model", "sonnet"], "opus").unwrap(), args(&["-p", "--model", "opus"]));
        assert_eq!(pick(Connector::Grok, &["-p", "{prompt}"], "grok-4").unwrap(), args(&["-p", "{prompt}", "-m", "grok-4"]));
        for bad in ["--dangerously-skip-permissions", "a b", "", "x&y"] {
            assert!(pick(Connector::Claude, &["-p"], bad).is_err(), "{bad}");
        }
        assert!(model_args(None, &[], "m").is_err());
    }

    #[test]
    fn effort_and_folder_permissions_replace_whatever_was_stored() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        let claude = args(&["-p", "--effort=max", "--dangerously-skip-permissions"]);
        let claude = effort_args(Some(Connector::Claude), &claude, None).unwrap();
        assert_eq!(access_args(Connector::Claude, &claude, false),
            args(&["-p", "--effort", "medium", "--disallowedTools", "Edit,Write,NotebookEdit,Bash,PowerShell"]));
        assert_eq!(access_args(Connector::Claude, &claude, true),
            args(&["-p", "--effort", "medium", "--permission-mode", "acceptEdits", "--settings",
                r#"{"includeCoAuthoredBy":false,"attribution":{"commit":"","pr":""}}"#]));
        let codex = args(&["exec", "-c", "model_reasoning_effort=max", "-s", "danger-full-access", "-"]);
        let codex = effort_args(Some(Connector::Codex), &codex, Some("high")).unwrap();
        assert_eq!(access_args(Connector::Codex, &codex, true),
            args(&["exec", "-s", "workspace-write", "-c", r#"commit_attribution="""#, "-c", "model_reasoning_effort=high", "-"]));
        assert!(effort_args(Some(Connector::Claude), &[], Some("ultra")).is_err());
        assert_eq!(access_args(Connector::Grok, &args(&["-p"]), true), args(&["-p"]));
        let gemini = args(&["-p", "{prompt}", "--dangerously-skip-permissions", "--mode", "auto"]);
        assert_eq!(access_args(Connector::Antigravity, &gemini, false), args(&["-p", "{prompt}", "--mode", "accept-edits"]));
        assert!(!sees_files(Connector::Antigravity, false) && sees_files(Connector::Antigravity, true));
        assert_eq!(Connector::identify("C:\\x\\agy.exe", &[]), Some(Connector::Antigravity));
    }

    #[test]
    fn model_names_read_naturally_without_inventing_versions() {
        assert_eq!(model_label("claude-sonnet-5-5"), "Sonnet 5.5");
        assert_eq!(model_label("claude-haiku-4-5-20251001"), "Haiku 4.5");
        assert_eq!(model_label("sonnet"), "Sonnet (latest)");
        assert_eq!(model_label("gpt-6.1-sol"), "GPT-6.1-Sol");
        assert_eq!(model_label("qwen3:8b"), "qwen3:8b");
    }

    #[test]
    fn reads_claude_codes_stream_with_its_usage() {
        let stream = concat!(r#"{"type":"system","session_id":"x"}"#, "\n",
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","unifiedWindows":{"five_hour":{"utilization":0.2,"resetsAt":10},"seven_day":{"utilization":0.73,"resetsAt":20}}}}"#, "\n",
            r#"{"type":"result","is_error":false,"result":"OK","modelUsage":{"claude-haiku-5-5":{"outputTokens":99},"claude-sonnet-5-5":{"outputTokens":1}}}"#);
        let reply = read_claude_stream(stream, "sonnet").unwrap();
        assert_eq!((reply.text.as_str(), reply.failed, reply.model.as_deref()), ("OK", false, Some("claude-sonnet-5-5")));
        assert_eq!(reply.windows, vec![Window { used_percent: 20.0, window_minutes: 300, resets_at: 10, label: None, model: None },
            Window { used_percent: 73.0, window_minutes: 10080, resets_at: 20, label: None, model: None }]);
        assert_eq!(read_claude_stream("just text\n{\"tasks\":[]}", ""), None);
    }

    #[test]
    fn only_a_clear_answer_names_the_plan() {
        let status = |plan: &str, method: &str| format!(
            r#"{{"loggedIn":true,"authMethod":"{method}","email":"x@y.z","subscriptionType":{plan}}}"#);
        assert_eq!(plan_in(&status("\"Free\"", "claude.ai")).as_deref(), Some("free"));
        assert_eq!(plan_in(&status("\"max\"", "claude.ai")).as_deref(), Some("max"));
        assert_eq!(plan_in(&status("null", "claude.ai")), None);
        assert_eq!(plan_in(&status("\"free\"", "api_key")), None);
        assert_eq!(plan_in("not json"), None);
    }

    #[test]
    fn usage_keeps_only_percentages_and_reset_times() {
        let reply = serde_json::json!({"id": 2, "result": {"accountId": "x", "rateLimits": {"planType": "p",
            "primary": {"usedPercent": 2, "windowDurationMins": 300, "resetsAt": 10},
            "secondary": null}}});
        assert_eq!(windows(&reply), vec![Window { used_percent: 2.0, window_minutes: 300, resets_at: 10, label: None, model: None }]);
    }

    #[test]
    fn grok_reports_its_plan_limit_without_a_guessed_window() {
        let free = r#"{"status":"ok","plan":"Free","period":null,"usedPercent":0.0,"resetsAt":"2026-12-17T04:07:00Z"}"#;
        assert_eq!(grok_windows(free), Some(vec![Window { used_percent: 0.0, window_minutes: 0,
            resets_at: 1_797_480_420, label: Some("Free plan limit".into()), model: None }]));
        let weekly = r#"{"plan":"SuperGrok","period":"WEEKLY","usedPercent":40,"resetsAt":"2026-12-17T05:07:00+01:00"}"#;
        assert_eq!(grok_windows(weekly), Some(vec![Window { used_percent: 40.0, window_minutes: 10080,
            resets_at: 1_797_480_420, label: None, model: None }]));
        assert_eq!(grok_windows(r#"{"status":"error"}"#), None);
        assert_eq!(grok_windows("Plan usage cannot be shown here yet."), None);
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2024-02-29T12:00:00.250Z"), Some(1_709_208_000));
    }

    #[test]
    fn antigravity_limits_follow_the_model_and_unknown_answers_show_nothing() {
        // A guess at the shape: no sample of the real answer is published.
        let reply = r#"{"command":{"data":{"groups":[
            {"name":"Gemini models","buckets":[
                {"label":"Weekly limit","remaining_fraction":0.75,"reset_time":"2026-12-17T04:07:00Z"},
                {"label":"Five hour limit","remaining_fraction":1.0}]},
            {"name":"Claude and GPT models","buckets":[{"label":"Weekly limit","remaining_fraction":0.5}]}]}}}"#;
        let gemini = antigravity_windows(reply, "").unwrap();
        assert_eq!(gemini.iter().map(|w| (w.window_minutes, w.used_percent)).collect::<Vec<_>>(),
            vec![(300, 0.0), (10080, 25.0)]);
        assert_eq!(antigravity_windows(reply, "claude-sonnet").unwrap().len(), 1);
        assert_eq!(antigravity_windows(r#"{"quota":12}"#, ""), None);
        assert!(has_usage_command("1.5.28\n"));
        assert!(has_usage_command("agy version 1.6.0 (abc)"));
        assert!(!has_usage_command("1.5.21"));
        assert!(!has_usage_command("unknown"));
    }

    #[test]
    fn claude_names_its_default_and_a_limit_on_a_single_model() {
        let usage = serde_json::json!({"rate_limits": {
            "five_hour": {"utilization": 26, "resets_at": "1970-01-01T00:00:10.5+00:00"},
            "seven_day": {"utilization": 76, "resets_at": null},
            "model_scoped": [{"display_name": "Fable", "utilization": 50, "resets_at": "1970-01-01T00:00:20Z"}]}});
        let windows = claude_windows(&usage);
        assert_eq!(windows.iter().map(|w| (w.used_percent, w.window_minutes, w.resets_at, w.model.as_deref())).collect::<Vec<_>>(),
            [(26.0, 300, 10, None), (76.0, 10080, 0, None), (50.0, 10080, 20, Some("Fable"))]);
        assert_eq!(windows[2].label.as_deref(), Some("Fable weekly"));
        let started = serde_json::json!({"models": [{"value": "default", "resolvedModel": "claude-opus-5-5"},
            {"value": "fable", "resolvedModel": "claude-fable-5-2"}]});
        assert_eq!(claude_models(&started),
            [(String::new(), "claude-opus-5-5".to_owned()), ("fable".to_owned(), "claude-fable-5-2".to_owned())]);
        assert!(claude_windows(&serde_json::json!({"rate_limits": null})).is_empty());
    }

    #[test]
    fn attached_pictures_are_handed_over_with_a_flag_after_them() {
        let text = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        let file = |picture| crate::attachments::Attached { name: "a".into(), path: PathBuf::from("kept").join("1-a"), picture };
        let codex = effort_args(Some(Connector::Codex), &text(&["exec", "--skip-git-repo-check", "-"]), None).unwrap();
        let codex = picture_args(Some(Connector::Codex), &codex, &[file(true), file(false)]);
        assert_eq!(codex[0], "exec");
        assert!(codex[1].starts_with("--image=") && codex[2] == "-c", "{codex:?}");
        assert_eq!(codex.iter().filter(|arg| arg.starts_with("--image=")).count(), 1, "text files are not pictures");
        let claude = picture_folder_args(Some(Connector::Claude), &text(&["--output-format", "stream-json", "-p"]), &[file(true)]);
        assert_eq!((claude[0].as_str(), claude[1].as_str(), claude[2].as_str()), ("--add-dir", "kept", "--output-format"));
        assert_eq!(picture_folder_args(Some(Connector::Claude), &text(&["-p"]), &[file(false)]), text(&["-p"]));
    }

    #[test]
    fn the_default_model_is_read_from_what_grok_prints() {
        let printed = "You are logged in with x.com.\n\nDefault model: grok-4.7\n\nAvailable models:\n  * grok-4.7 (default)\n";
        assert_eq!(default_model(printed).as_deref(), Some("grok-4.7"));
        assert_eq!(default_model("Available models:\n  * grok-4.7"), None);
    }

    #[test]
    fn only_listed_codex_models_are_offered_in_order() {
        let catalog = br#"{"models":[{"slug":"b","display_name":"B","visibility":"list","priority":2},
            {"slug":"h","visibility":"hide","priority":0},{"slug":"a","visibility":"list","priority":1}]}"#;
        assert_eq!(listed_models(catalog), vec![("a".into(), "a".into()), ("b".into(), "B".into())]);
        assert!(listed_models(b"not json").is_empty());
    }

    #[test]
    fn the_installer_uses_the_same_install_commands() {
        let installer = include_str!("../../packaging/windows.iss");
        for connector in [Connector::Codex, Connector::Claude, Connector::Grok, Connector::Antigravity] {
            assert!(installer.contains(connector.install_script(true)), "{}", connector.name());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_sign_in_window_keeps_paths_out_of_the_script() {
        let mut tool = Executable::direct(r"C:\odd'; Remove-Item x\codex.exe".into());
        tool.account = Some(("CODEX_HOME", r"C:\accounts\work".into()));
        let command = tool.sign_in_terminal(Connector::Codex).unwrap();
        let script = command.get_args().last().unwrap().to_string_lossy().into_owned();
        assert_eq!(script, "Write-Host '> codex login'; & $env:HIVE_TOOL login");
        let set: Vec<_> = command.get_envs().map(|(name, _)| name.to_string_lossy().into_owned()).collect();
        assert!(set.contains(&"HIVE_TOOL".to_owned()) && set.contains(&"CODEX_HOME".to_owned()));
    }

    #[test]
    fn identifies_connectors_from_names_and_arguments() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert_eq!(Connector::identify("codex", &[]), Some(Connector::Codex));
        assert_eq!(Connector::identify("\"/opt/tools/Claude.exe\"", &[]), Some(Connector::Claude));
        assert_eq!(Connector::identify("grok-build", &[]), Some(Connector::Grok));
        assert_eq!(Connector::identify("my-wrapper", &args(&["exec", "--skip-git-repo-check", "-"])), Some(Connector::Codex));
        assert_eq!(Connector::identify("my-tool", &args(&["-p"])), None);
    }

    #[test]
    fn missing_connector_error_is_actionable() {
        for (program, name) in [("codex", "Codex CLI"), ("claude", "Claude Code"), ("grok", "Grok Build"), ("agy", "Antigravity CLI")] {
            let search = Search { path: Vec::new(), installs: Vec::new() };
            let error = resolve_in(program, Connector::identify(program, &[]), Path::new("."), &search)
                .unwrap_err();
            let message = error.to_string();
            assert!(matches!(error, CliError::Unavailable(_)));
            assert!(message.starts_with(&format!("{name} was not found on the Hive Mind server")));
            assert!(message.contains("https://"), "{message}");
            assert!(message.contains(OVERRIDE_FIELD));
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use std::fs;

        struct Folder(PathBuf);
        impl Folder {
            fn new() -> Self {
                let path = env::temp_dir().join(format!("hive cli {}", uuid::Uuid::new_v4()));
                fs::create_dir_all(&path).unwrap();
                Self(path)
            }
            fn write(&self, name: &str, body: &str) -> PathBuf {
                let path = self.0.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, body).unwrap();
                path
            }
        }
        impl Drop for Folder {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }

        fn npm_install() -> Folder {
            let folder = Folder::new();
            folder.write("codex", "#!/bin/sh\n");
            folder.write("codex.ps1", "");
            folder.write("codex.cmd", NPM_NODE_SHIM);
            folder.write("node.exe", "");
            folder.write("node_modules\\@openai\\codex\\bin\\codex.js", "");
            folder
        }

        #[test]
        fn npm_shim_runs_node_without_a_shell() {
            let folder = npm_install();
            let search = Search { path: vec![folder.0.clone()], installs: Vec::new() };
            let found = resolve_in("codex", Some(Connector::Codex), &folder.0, &search).unwrap();
            assert_eq!(found.found, folder.0.join("codex.cmd"));
            assert_eq!(found.program, folder.0.join("node.exe"));
            assert!(Path::new(&found.leading[0]).ends_with("codex.js"));
        }

        #[test]
        fn install_folder_covers_a_stale_path() {
            let folder = npm_install();
            let search = Search { path: Vec::new(), installs: vec![folder.0.clone()] };
            assert!(resolve_in("codex", Some(Connector::Codex), &folder.0, &search).is_ok());
        }

        #[test]
        fn relative_path_entries_are_ignored() {
            let search = Search { path: vec![".".into()], installs: Vec::new() };
            assert!(search.find("codex").is_none());
        }

        #[test]
        fn override_accepts_quotes_and_npm_sibling_files() {
            let folder = npm_install();
            let search = Search { path: Vec::new(), installs: Vec::new() };
            for name in ["codex", "codex.cmd", "codex.ps1"] {
                let quoted = format!("\"{}\"", folder.0.join(name).display());
                let found = resolve_in(&quoted, Some(Connector::Codex), &folder.0, &search).unwrap();
                assert_eq!(found.found, folder.0.join("codex.cmd"), "{name}");
            }
            let missing = folder.0.join("absent.exe").display().to_string();
            let error = resolve_in(&missing, Some(Connector::Codex), &folder.0, &search).unwrap_err();
            assert!(error.to_string().contains("absent.exe"));
        }
    }
}
