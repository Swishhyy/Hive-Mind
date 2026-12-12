# Hive-Mind

Hive-Mind is an open-source, self-hosted AI orchestrator. A model you choose breaks larger requests into tasks, delegates them to the agents best suited for each one, and carries project context forward so you spend less time repeating instructions and coordinating handoffs.

Set project rules and routines with files like `AGENTS.md` or `CLAUDE.md`. Hive-Mind is designed to use those instructions when refining your prompts, ask clarifying questions when something is missing, and follow your preferences for when to pause and ask for input.

Run the orchestrator with a local model, a hosted model API, or an existing account through a supported integration. Hive-Mind itself is free and has no required API subscription. The model you choose affects how well it plans and delegates, and hosted providers may charge separately. The project also aims to support multiple authorized accounts for individuals and teams.

Use a local Markdown vault, including an Obsidian vault, to keep project rules, decisions, references, and previous work together. Hive-Mind can pull relevant notes into future tasks so agents can pick up where they left off and follow your coding conventions. If you use a hosted model, relevant context may be sent to that provider.

## Current status

Hive-Mind is in early beta. You can run it locally or connect the desktop app to a self-hosted server. The beta includes assistant chat, configurable agent teams, task planning and delegation, and context retrieval from local Markdown vaults.

Ollama is the easiest way to get started. OpenAI-compatible APIs and official CLI adapters for Codex, Claude Code, Grok Build, and Google Antigravity are also configurable. The CLI adapters still need end-to-end testing with signed-in accounts.

Multi-account collaboration, interactive prompt refinement, and automatic vault organization are still in development.

## How to use

Download and run `Hive-Mind-Setup.exe` from [GitHub Releases](https://github.com/Swishhyy/Hive-Mind/releases). Open Hive-Mind from the Start menu and it goes straight to chat, where you can add your first AI. To connect to a server, or host one for other devices, open **Settings** and then **Connection**.

### Startup flags

- `--server` starts the headless API and uses `HIVE_API_TOKEN` for authentication.
- `--client` opens the desktop client for an existing server.
- No mode flag opens the desktop app with a workspace on this computer.

## Documentation

- [Import plugins and move project context](docs/imports.md)
- [Team execution and live activity](docs/team-execution.md)
- [Code layout](docs/code-layout.md)

## License

[Apache License 2.0](LICENSE)
