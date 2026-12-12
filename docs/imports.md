# Import from AI platforms

Open **Plugins** or **Advanced → Import from AI platforms**. Choose a local folder, a file, a ZIP or the root URL of a public GitHub repository. The desktop also offers local scan buttons for existing .claude, .codex, .gemini and .grok folders. Choose a custom path for nonstandard profiles. The app only reads the source and installs reviewed items into the current Hive-Mind workspace.

## Move an existing conversation

1. Click **Copy handoff prompt** and paste it into the earlier conversation on the other platform.
2. Read the resulting summary and remove sensitive details. Paste the response starting with `/hive-import` into Hive-Mind chat and press Send. The desktop opens a preview without asking a model. For plain JSON use the Advanced import box.
3. Review each item, edit its name or content if needed and choose **Install in Hive-Mind**. Existing skills and servers are protected against replacement.
4. Use `/project-context` followed by your next request to load the imported summary. This brings over selected context, not the original chat history.

Example handoff

```json
{"skills":[{"name":"project-context","body":"Use Rust. Run cargo test --all-targets before release."}],"mcpServers":{}}
```

## Supported components

- A Markdown file or a folder containing SKILL.md. A folder scan also checks direct children of skills/ or the selected directory. Markdown instructions are imported as skills. Supporting scripts, lifecycle hooks and other files are not installed.
- JSON objects with mcpServers, mcp_servers or servers, and Codex TOML mcp_servers tables. The importer accepts command and arguments or a plain HTTP(S) URL. It omits headers and environment blocks. Check arguments, paths and skill text for embedded secrets. Configure credentials separately under **Tools & MCP**.
- ZIPs and public repository snapshots up to 16 MiB. Preview reads portable SKILL.md and MCP JSON files in memory. It skips unsupported components and shows up to 64 items. Use a smaller folder for larger projects.

Only an administrator can install. The selected item goes to the connected workspace, which may be on a remote server. MCP definitions start unassigned with no tool grants. Connecting a command-based server can run software on the host. Inspect the source and install any required runtime separately. Hive-Mind never modifies a provider installation and does not sync future upstream changes.
