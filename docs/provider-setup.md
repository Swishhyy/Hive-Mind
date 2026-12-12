# Connecting real AI providers

1. Start the desktop and connect to the bundled server (or a remote server as administrator).
2. Open **AIs**.
3. Press Add AI, choose what it is, give it a name, tick every role it should do and any rules, then press Add and test. The AI with the Orchestrator role is the one you talk to, and it hands work to the others; the first AI you add gets that role. The Advisor role marks an AI the orchestrator consults when it is stuck. Several AIs can share any role, and one AI can hold several; Make primary chooses which one goes first for a role; the others take over if it fails. The AIs page warns about roles no AI has, and "Which model for which role?" there suggests a model, a minimum and an effort for each ready-made role. ChatGPT, Claude and Grok entries have a Model choice: Codex lists the models your sign-in offers, Claude offers exact versions or names that always follow the latest, and any other name can be typed. A connection test records the version that really ran. Left on Default, a card names the model the tool would use, except for Antigravity, which does not say. Add the same account more than once to use different models for different roles.

Cards show the usage each tool reports (five-hour and weekly for ChatGPT and Claude, plus a model's own weekly limit such as Fable's on an AI that uses it), and **Sign-ins** on the same page shows who each account is signed in as, with the email mostly hidden, and adds another Claude or ChatGPT account; Antigravity does not say who is signed in. Under **Usage limits** on the same page you can set a weekly and a 5-hour limit: past it, the next AI with the same role takes over, and if there is none you are asked before the reply goes anywhere else. A card past your limit is marked yellow and a used-up one red, and a red banner shows on every page when no AI can be used.

Claude Code's own advisor step is switched off for Hive Mind's replies, because it can take longer than the rest of the reply; use the Advisor role instead. Each ChatGPT or Claude entry also has an Effort setting. It is Medium unless you choose otherwise, and is passed on every call, so a tool's own setting cannot raise it.

The paperclip beside the message box (or dragging files onto the window) attaches up to five pictures or text files, 8 MB each and 15 MB together, to one message. The server keeps its copy only until that reply ends. Text is added to the prompt, cut off with a note if very long. Claude and ChatGPT can look at pictures; other AIs are told they cannot see them.

The folder button beside the message box points ChatGPT, Claude and Grok at your own project, or clones one with the GitHub CLI (`gh auth login` first). It is read only until you tick "AIs may change files here"; Grok stays read only. Codex then uses its workspace-write sandbox and Claude Code accepts edits, with other commands following your own Claude settings. Changed files are listed under the reply. Settings > Folder & Git shows the repository detected for the folder and holds two switches, both off: commit what the AIs change (your Git identity, nothing pushed, files you had already changed left alone), and add an AI co-author line to those commits. Local models and APIs cannot open files.

If an AI fails during team work (signed out, out of usage, unreachable or timed out), the others with its role take over, which uses their allowance, and the answer says who stood in. Chatting with one AI by name never switches. The Team page also picks the orchestrator and advisor, with the review setting. Roles & rules holds the ready-made roles and your own, each with optional instructions. A Codex or Claude entry can use a second account, which the official CLI keeps in its own folder under `.hive-mind-accounts` in the server user's home.
4. List models for Ollama or compatible APIs, and select a model if needed; save again.
5. Claude Code needs a paid Claude plan or an API key; testing says so when the sign-in reports the free plan, without sending a prompt. Testing sends a real prompt and may consume plan usage or API credits. A response confirms end-to-end access.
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
