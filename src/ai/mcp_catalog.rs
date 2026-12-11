//! The editors offered ready-made. Hive-Mind ships none of these servers and downloads
//! nothing: each entry is how to reach the one the user installs or switches on.

use crate::mcp::Server;
use anyhow::{bail, Context, Result};
use serde_json::Value;

pub struct Starter {
    pub id: &'static str,
    pub title: &'static str,
    /// Who makes it, so nobody mistakes a community add-on for the editor's own.
    pub made_by: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub url: &'static str,
    pub steps: &'static [&'static str],
    pub guide: &'static str,
}

#[cfg(windows)]
const UNITY_INSTALL: &str = "Install Unity's command-line tool: winget install Unity.CLI";
#[cfg(not(windows))]
const UNITY_INSTALL: &str = "Install Unity's command-line tool: curl -fsSL https://unity.com/install.sh | bash";

pub const STARTERS: &[Starter] = &[
    Starter {
        id: "unity", title: "Unity", made_by: "Official, from Unity",
        program: "unity", args: &["mcp"], url: "",
        steps: &[UNITY_INSTALL, "Run: unity auth login", "Open your project (Unity 6 or later) and run: unity pipeline install"],
        guide: "https://docs.unity.com/en-us/unity-cli/replace-mcp-server-unity-cli",
    },
    Starter {
        id: "unreal", title: "Unreal Engine", made_by: "Official, from Epic (experimental)",
        program: "", args: &[], url: "http://127.0.0.1:8000/mcp",
        steps: &["Use Unreal Engine 5.8 or later", "In Edit > Plugins turn on Unreal MCP and All Toolsets, then restart",
            "Keep the editor open. If it is not running, enter ModelContextProtocol.StartServer in the console"],
        guide: "https://dev.epicgames.com/documentation/unreal-engine/unreal-mcp-in-unreal-editor",
    },
    Starter {
        id: "blender", title: "Blender", made_by: "Official, from Blender Lab",
        program: "uv", args: &["--directory", crate::mcp::UNFILLED, "run", "blender-mcp"], url: "",
        steps: &["Follow Blender's page: install their MCP add-on in Blender, install uv, and download the server",
            "Below, replace PUT-THE-FOLDER-HERE with the downloaded folder that holds pyproject.toml", "Keep Blender open with the add-on running"],
        guide: "https://www.blender.org/lab/mcp-server/",
    },
    Starter {
        id: "roblox", title: "Roblox Studio", made_by: "Official, built into Studio (Windows and Mac)",
        program: "cmd.exe", args: &["/c", "%LOCALAPPDATA%\\Roblox\\mcp.bat"], url: "",
        steps: &["Update Roblox Studio and open your place", "Open Assistant > … > Manage MCP Servers",
            "Turn on Enable Studio as MCP server"],
        guide: "https://create.roblox.com/docs/studio/mcp",
    },
    Starter {
        id: "visual-studio", title: "Visual Studio", made_by: "Community add-on by CodingWithCalvin (not Microsoft)",
        program: "", args: &[], url: "http://localhost:5050",
        steps: &["In Extensions > Manage Extensions install MCP Server by CodingWithCalvin, then restart",
            "Choose Tools > MCP Server > Start Server"],
        guide: "https://github.com/CodingWithCalvin/VS-MCPServer",
    },
    Starter {
        id: "vscode", title: "Visual Studio Code", made_by: "DebugMCP, from Microsoft's GitHub. Debugging tools only",
        program: "", args: &[], url: "http://localhost:3001/mcp",
        steps: &["Install the extension ozzafar.debugmcpextension", "Keep VS Code open on your project"],
        guide: "https://github.com/microsoft/DebugMCP",
    },
    Starter {
        id: "jetbrains", title: "JetBrains IDEs", made_by: "Official, built into the IDE (2025.2 or later)",
        program: "", args: &[], url: "",
        steps: &["In the IDE open Settings | AI | MCP Server and select Enable MCP Server",
            "Press Copy Stdio Config (or Copy HTTP Stream Config) and paste it below"],
        guide: "https://www.jetbrains.com/help/idea/mcp-server.html",
    },
];

pub fn starter(id: &str) -> Option<&'static Starter> {
    STARTERS.iter().find(|starter| starter.id == id)
}

impl Starter {
    pub fn server(&self) -> Server {
        Server {
            program: self.program.into(),
            args: self.args.iter().map(|arg| (*arg).into()).collect(),
            url: (!self.url.is_empty()).then(|| self.url.into()),
            ..Server::default()
        }
    }
}

/// Reads the settings block editors let you copy, whole or just the one server in it.
pub fn pasted(text: &str) -> Result<Server> {
    let value: Value = serde_json::from_str(text.trim().trim_end_matches(','))
        .context("That is not a settings block. Paste exactly what the editor copied")?;
    let one = ["mcpServers", "servers"].iter()
        .find_map(|key| value[*key].as_object().and_then(|servers| servers.values().next()))
        .unwrap_or(&value);
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let pairs = |value: &Value| value.as_object().into_iter().flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned()))).collect();
    let server = Server {
        program: text(&one["command"]).unwrap_or_default(),
        args: one["args"].as_array().into_iter().flatten().filter_map(text).collect(),
        url: text(&one["url"]),
        env: pairs(&one["env"]),
        headers: pairs(&one["headers"]),
        sse: one["type"] == "sse",
        allowed_tools: Vec::new(),
    };
    if server.program.is_empty() && server.url.is_none() {
        bail!("That block names no command or address");
    }
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_complete_and_reads_back() {
        for starter in STARTERS {
            assert!(crate::library::valid_id(starter.id) && !starter.steps.is_empty() && starter.guide.starts_with("https://"));
            // Nothing may fetch and run a package by name each time it starts.
            assert!(!["npx", "uvx", "pipx"].contains(&starter.program), "{}", starter.id);
            // These two cannot be saved until the user supplies what only they have.
            assert_eq!(starter.server().check().is_ok(), !["jetbrains", "blender"].contains(&starter.id), "{}", starter.id);
        }
        let whole = pasted(r#"{"mcpServers":{"idea":{"command":"java","args":["-jar","a.jar"],"env":{"PORT":"64342"}}}}"#).unwrap();
        assert_eq!((whole.program.as_str(), whole.args.len(), whole.env["PORT"].as_str()), ("java", 2, "64342"));
        let sse = pasted(r#"{"type":"sse","url":"http://127.0.0.1:64342/sse","headers":{"X":"1"}},"#).unwrap();
        assert!(sse.sse && sse.url.is_some() && sse.headers.len() == 1);
        assert!(pasted("{}").is_err() && pasted("run this").is_err());
    }
}
