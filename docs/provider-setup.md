# Connecting real AI providers

1. Start the desktop and connect to the bundled server (or a remote server as administrator).
2. Open AI Providers and load project settings.
3. Select an agent ID, provider, role, model/endpoint and rules. Save the provider. To use it independently, create its standalone assistant.
4. List models for Ollama or compatible APIs, and select a model if needed; save again.
5. Test AI connection. This sends a real prompt and may consume plan usage or API credits. A response confirms end-to-end access.
6. Open Chat and select the new assistant. For teams, open Assistants and enter coordinator/member IDs, then save.

Ollama: install on the server, start Ollama, pull qwen2.5:7b (or your preferred model), use http://127.0.0.1:11434. For remote Ollama use its reachable address. No API key needed.

OpenAI-compatible: configure endpoint including /v1, model ID, and optional API key environment variable name. Supply the environment variable to the server process and restart it if needed. Explicitly enable compatible API usage; may incur fees. BionicGPT is supported via compatible endpoints.

Codex: install/authenticate the official Codex CLI on the server, then use codex exec --skip-git-repo-check - (stdin). Claude Code: install/authenticate the official CLI, use claude -p with stdin only where the applicable provider terms permit. Grok Build: install/authenticate official grok, use grok -p with prompt argument and read-only/research tool allowlist. Command profiles may execute native tools and require explicit enablement. Never share provider credentials or use unauthorized subscription bridging. Grok prompt arguments may be visible to local processes; avoid sensitive content. On Windows long arguments are limited; use shorter prompts or a stdin adapter. These are official CLI invocations, not a replacement authentication flow.

## Finding the CLI and diagnosing failures

The server looks for `codex`, `claude` or `grok` on its own PATH, then in the official install folders (for a server started before the tool was installed). On Windows it accepts `.exe` files and the `.cmd` shims that npm creates. Leave the executable path override blank unless the tool lives somewhere else; a full path to the `.exe` or `.cmd` works, with or without quotes.

- HM-2003: the server cannot find or start the executable. Install it on the server for the server's OS user, restart Hive-Mind, or set the override.
- HM-2004: the executable runs but is not signed in. Run the official sign-in command (`codex login`, `claude auth login` or `grok login`) as that user. Grok has no status command, so its sign-in failures are recognized from its error message.
- HM-2001: any other provider failure, with the tool's own message.

All provider connections are server-side. Native clients must be installed and authenticated on the server host. Local CLI command adapters are not available to non-admin project users. No automatic account switching or credential extraction. The provider test itself does not enforce read-only OS sandboxing; use only trusted clients and project permissions.


## MCP model bridges

A trusted stdio MCP server can serve as a provider if it offers a prompt tool. The tool must accept a JSON object with a `prompt` string and return text content. Configure the agent provider in the project JSON:

```json
{"kind":"mcp_tool","server":{"program":"/path/to/bridge","args":[],"allowed_tools":["ask"]},"tool":"ask"}
```

Enable command agents, MCP servers, and MCP calls in the project's autonomy policy. Hive-Mind launches the configured bridge on the server host. Claude and Codex CLI profiles still work independently. An MCP bridge for either must expose an inference tool matching this contract.
