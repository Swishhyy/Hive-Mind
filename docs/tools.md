# Comfort settings and tools

The autonomy profile is explicit configuration, never model-controlled.

- cautious: plan and review before running; MCP operations require approval.
- balanced: direct objective execution; MCP operations still require approval.
- unattended: direct objective execution and preauthorized MCP operations without routine prompts.

Independent switches grant command-agent execution, compatible API usage, MCP server launching, and MCP invocation. All are off by default. Unattended does not override these switches or tool allowlists. Command agents and MCP servers execute with your operating-system privileges; these flags are not an OS sandbox.

Example MCP configuration (replace executable with your own trusted installed server):

```json
"mcp_servers": {
  "media": {
    "program": "/path/to/trusted-mcp-server",
    "args": [],
    "allowed_tools": ["inspect_media"]
  }
}
```

Discovery reports installed binaries like FFmpeg, Blender, Git and Ollama if available on PATH. It does not turn a binary into an MCP server or install anything. MCP stdio supports initialization, paginated tool listing and explicit calls. Remote HTTP MCP, automatic LLM tool calling, per-assistant tool scopes and OS-level sandboxing are not implemented yet.
