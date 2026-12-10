# Architecture

The CLI is a thin entry point; model definitions, providers, scheduling and memory are separate modules. Assistants are role configurations and teams, not synonymous with provider accounts.

The coordinator emits a bounded dependency graph. The deterministic scheduler validates unique task IDs, dependency existence, cycles and authorized agent membership. Completed task outputs become bounded context for dependent tasks. A failed dependency blocks downstream work. Checkpoints are saved before launching and after completing each task.

The Markdown vault is portable. Search uses keyword overlap, excludes symlinks and hidden paths, and caps injected context. Session logs are marked unverified; they are not approval records. Keep secrets outside vaults.

## Limitations and next implementation work

This is an initial executable CLI architecture, not a finished production system. It uses a single local process and JSON checkpoints. It does not yet provide MCP bidirectional delegation or automatic agent tool routing, ACP, provider-specific authentication, account management, distributed workers, Git worktree isolation, automatic merge and test gates, GUI, semantic search, automatic memory consolidation, interactive clarification, durable direct chat history or automated retries. Command agents may modify files and must be explicitly trusted; process termination may not terminate every descendant. Resume can repeat interrupted work, so adapters must be idempotent. Concurrent invocations against the same run are unsupported. Provider adapters need integration testing against each official client. Completion means the provider returned successfully, not that a software deliverable was independently verified.

## Security boundaries

Treat model output and memory as untrusted data. Only application configuration controls executable names and authorized agents. Do not execute commands suggested by an LLM directly. Provider credentials stay in their official clients. Future distributed workers require mutual authentication, scoped authorization, explicit contributor consent and isolated workspaces.
