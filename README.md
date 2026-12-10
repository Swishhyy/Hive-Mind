# Hive-Mind

A local-first AI workforce orchestrator with portable Markdown memory, specialized assistants, and configurable model teams.

## Quick start

Install Rust and Ollama, then:

```sh
ollama pull qwen2.5:7b
cargo run -- init
cargo run -- assistants
cargo run -- chat general "Help me design a Roblox game"
cargo run -- plan team "Design and review a trading system"
cargo run -- resume <run-id>
cargo run -- status <run-id>
```

Use `cargo run -- run team "objective"` to plan and execute immediately. Review the plan before executing untrusted or consequential work. Open the generated vault folder in Obsidian.

## What works in this prototype

- Local Ollama inference and configurable assistants with dedicated roles.
- Task DAG validation, parallel local model calls, dependency-aware scheduling and per-agent concurrency.
- Persistent JSON checkpoints and resumable pending tasks.
- Bounded Markdown retrieval and unverified session archives.
- Explicit stdin/stdout process adapter for provider-supported integrations.

The command adapter is not a sandbox. Only configure executable adapters you trust; they operate with your user permissions. Commands are serialized within one run to reduce workspace collisions. Do not run multiple command-based runs against the same workspace. Cloud subscriptions must be used through official, authorized integrations; Hive-Mind does not collect session tokens, pool usage limits, or switch to billed APIs automatically.

## Documentation

- [Architecture and limitations](docs/architecture.md)
- [Configuration example](examples/hive.json)

Licensed under Apache-2.0.

## Orchestrator backends and comfort settings

Ollama is the recommended default. BionicGPT and other OpenAI-compatible inference services can be configured as any agent, including an assistant's coordinator:

```json
{"kind":"open_ai_compatible","endpoint":"http://localhost/v1","model":"your-model","api_key_env":"BIONIC_API_KEY"}
```

Enable `allow_external_api` in autonomy settings before using a compatible endpoint. Explicit API usage may incur fees. Never put credentials into the vault or configuration.

```sh
cargo run -- tools
cargo run -- permissions
cargo run -- mcp-list my-server --approve
cargo run -- mcp-call my-server my-tool '{"example":true}' --approve
```

Tool discovery scans PATH without executing binaries. MCP servers are individually configured and tools are allowlisted. See [comfort settings and tools](docs/tools.md).

## Launch scripts

On Windows: `run.bat`. On Linux/macOS: `./run.sh`.

Both scripts initialize the default configuration on first launch without arguments, then display available commands. Pass any CLI arguments directly, for example `./run.sh assistants` or `run.bat chat general "Hello"`. Rust and Cargo must already be installed.
