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
