# Import from AI platforms

Open **Plugins → Import from AI platforms**. Choose a local folder, a file, a ZIP or the root URL of a public GitHub repository. The app only reads the source and installs reviewed items into the current Hive-Mind workspace.

The scan buttons read these places in your home folder. Choose a custom path for anything stored elsewhere.

| Button | Read |
| --- | --- |
| Scan Claude | `.claude/` skills and `.claude.json` user-wide servers |
| Scan Codex | `.codex/config.toml`, `.codex/skills/`, `.agents/skills/` |
| Scan Gemini | `.gemini/settings.json`, `.gemini/config/mcp_config.json` (Antigravity), `.gemini/skills/`, `.agents/skills/` |
| Scan Grok | `.grok/config.toml`, `.grok/skills/`, `.agents/skills/` |

Claude servers added for a single project, skills installed by Claude or Grok plugin marketplaces and Antigravity's own skills folders are not scanned.

## Move an existing conversation

1. Click **Copy handoff prompt** and paste it into the earlier conversation on the other platform.
2. Read the resulting summary and remove sensitive details. Paste the response containing `/hive-import` into Hive-Mind chat and press Send. The desktop opens a preview without asking a model, even if the reply has an introduction or a code fence around it. For plain JSON use the import box under **Team → Your setup**.
3. Review each item, edit its name or content if needed and choose **Install in Hive-Mind**. Existing skills and servers are never replaced by installing.
4. Use `/project-context` followed by your next request to load the imported summary. This brings over selected context, not the original chat history.

Example handoff

```json
{"skills":[{"name":"project-context","body":"Use Rust. Run cargo test --all-targets before release."}],"mcpServers":{}}
```

## Supported components

- A Markdown file or a folder containing SKILL.md. A folder scan also checks direct children of skills/ or the selected directory. Markdown instructions are imported as skills. Supporting scripts, lifecycle hooks and other files are not installed.
- JSON objects with mcpServers, mcp_servers or servers, and Codex or Grok TOML mcp_servers tables. The importer accepts command and arguments or a plain HTTP(S) address (`url`, `httpUrl` or `serverUrl`) and keeps the older SSE transport marked. It omits headers and environment blocks. Check arguments, paths and skill text for embedded secrets. Configure credentials separately under **Tools & MCP**.
- ZIPs and public repository snapshots up to 16 MiB. Preview reads portable skills and MCP settings in memory and shows up to 64 items. Use a smaller folder for larger projects.

The preview lists what was left out and why: disabled servers, addresses that may carry credentials, hooks, commands, agents, a skill's supporting files and files that could not be read. Entries whose name is invalid or already in use must be renamed before they can be installed.

## Manage what you imported

The server records each import in `.hive/plugins.json`: the source (repository address, folder or file name, tool or pasted handoff), the revision (the Git commit for GitHub, otherwise a hash of the content), the first line of the plugin's license file and a hash of what was installed. The **Plugins** page lists them.

- **Update**: preview the same source again. A changed entry shows the lines that differ and an **Update** button. Nothing updates by itself.
- **Your edits win**: if you changed an imported skill or server, it is not updated or rolled back, and **Remove** only stops tracking it. A server with environment or header values you added is also kept, and is never pointed at a new program or address while it holds them.
- **Roll back** returns to the version before the last update.
- **Switch off** a skill for the project or for particular AIs. A team reply reaches every member, so a skill switched off for any of them is refused for that team chat. MCP servers are switched per AI under **Tools & MCP**.

Skills installed before this record existed, or written by hand, are not listed. Supporting reference files and assets are still not imported.

Only an administrator can install or manage. The selected item goes to the connected workspace, which may be on a remote server. MCP definitions start unassigned with no tool grants. Connecting a command-based server can run software on the host. Inspect the source and install any required runtime separately. Hive-Mind never modifies a provider installation and does not check sources for updates on its own.
