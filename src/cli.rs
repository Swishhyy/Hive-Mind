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

const OVERRIDE_FIELD: &str = "Settings > AI Providers > Optional executable path override";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    Codex,
    Claude,
    Grok,
}

impl Connector {
    pub fn identify(program: &str, args: &[String]) -> Option<Self> {
        let file = unquote(program).rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
        let stem = [".exe", ".cmd", ".bat", ".ps1"].iter()
            .find_map(|extension| file.strip_suffix(extension)).unwrap_or(&file);
        match stem {
            "codex" => return Some(Self::Codex),
            "claude" => return Some(Self::Claude),
            "grok" | "grok-build" => return Some(Self::Grok),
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
        match self { Self::Codex => "Codex CLI", Self::Claude => "Claude Code", Self::Grok => "Grok Build" }
    }

    fn command_name(self) -> &'static str {
        match self { Self::Codex => "codex", Self::Claude => "claude", Self::Grok => "grok" }
    }

    fn login(self) -> &'static str {
        match self { Self::Codex => "codex login", Self::Claude => "claude auth login", Self::Grok => "grok login" }
    }

    fn install(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Self::Codex, true) => "powershell -ExecutionPolicy ByPass -c \"irm https://chatgpt.com/codex/install.ps1 | iex\"\n  or: npm install -g @openai/codex",
            (Self::Codex, false) => "curl -fsSL https://chatgpt.com/codex/install.sh | sh\n  or: npm install -g @openai/codex",
            (Self::Claude, true) => "irm https://claude.ai/install.ps1 | iex   (in PowerShell)",
            (Self::Claude, false) => "curl -fsSL https://claude.ai/install.sh | bash",
            (Self::Grok, true) => "irm https://x.ai/cli/unified/install.ps1 | iex   (in PowerShell)",
            (Self::Grok, false) => "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
        }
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
}

impl Executable {
    fn direct(path: PathBuf) -> Self {
        Self { found: path.clone(), program: path, leading: Vec::new() }
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.leading);
        // The desktop's local server has no console; keep console tools from opening one.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command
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
        let known = name == "node" || Connector::identify(name, &[]).is_some();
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

fn not_found(connector: Option<Connector>, program: &str) -> CliError {
    let name = label(connector, program);
    let lookup = if cfg!(windows) { "where.exe" } else { "command -v" };
    CliError::Unavailable(match connector {
        Some(known) => format!(
            "{name} was not found on the Hive-Mind server.\n\n\
             Install it on the computer that runs the Hive-Mind server, as the same OS user:\n  {}\n\
             Then run `{}` there and restart Hive-Mind so the server sees the new PATH.\n\n\
             Already installed? Run `{lookup} {}` on that computer, put the full path in {OVERRIDE_FIELD}, \
             then Save provider and test again.",
            known.install(), known.login(), known.command_name()),
        None => format!("{name} was not found on the Hive-Mind server. Install it there or configure its full path."),
    })
}

fn bad_override(connector: Option<Connector>, program: &str, path: &Path) -> CliError {
    let hint = if cfg!(windows) { " Use the .exe or .cmd file." } else { "" };
    let install = connector.map(|known| format!("\n\nIf {} is not installed on the server yet:\n  {}", known.name(), known.install()))
        .unwrap_or_default();
    CliError::Unavailable(format!(
        "{}: the configured executable path is not a program the Hive-Mind server can run:\n  {}\n\n\
         Check that the file exists on the server.{hint} Fix or clear {OVERRIDE_FIELD}, \
         then Save provider and test again.{install}",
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
            "{} is only partly installed: {} points to a missing file. Reinstall it on the Hive-Mind server.",
            label(connector, program), found.display())));
    }
    if !needs_node {
        return Ok(Executable { found, program: target, leading: Vec::new() });
    }
    let beside = folder.join("node.exe");
    let node = if is_runnable(&beside) { Some(beside) } else { search.find("node").filter(|path| !is_batch(path)) };
    let node = node.ok_or_else(|| CliError::Unavailable(format!(
        "{} was found ({}) but needs Node.js, which the Hive-Mind server cannot find. \
         Install Node.js on the server, then restart Hive-Mind.",
        label(connector, program), found.display())))?;
    Ok(Executable { found, program: node, leading: vec![target.into_os_string()] })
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
        // Grok has no status command, so read the failed run's own message.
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
    CliError::SignedOut(format!(
        "{} is installed on the Hive-Mind server ({}) but is not signed in.\n\n\
         On that computer, as the OS user running the server, run:\n  {}\nThen test again. \
         Sign-in stays with the official CLI; Hive-Mind does not ask for or store your credentials.",
        connector.name(), executable.found.display(), connector.login()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for (program, name) in [("codex", "Codex CLI"), ("claude", "Claude Code"), ("grok", "Grok Build")] {
            let search = Search { path: Vec::new(), installs: Vec::new() };
            let error = resolve_in(program, Connector::identify(program, &[]), Path::new("."), &search)
                .unwrap_err();
            let message = error.to_string();
            assert!(matches!(error, CliError::Unavailable(_)));
            assert!(message.starts_with(&format!("{name} was not found on the Hive-Mind server")));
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
