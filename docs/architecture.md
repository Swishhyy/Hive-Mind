# Architecture

The CLI is a thin entry point; model definitions, providers, scheduling and memory are separate modules. Assistants are role configurations and teams, not synonymous with provider accounts.

The coordinator emits a bounded dependency graph. The deterministic scheduler validates unique task IDs, dependency existence, cycles and authorized agent membership. Completed task outputs become bounded context for dependent tasks. A failed dependency blocks downstream work. Checkpoints are saved before launching and after completing each task.

The Markdown vault is portable. Search uses keyword overlap, excludes symlinks and hidden paths, and caps injected context. Session logs are marked unverified; they are not approval records. Keep secrets outside vaults.

## Security boundaries

Treat model output and memory as untrusted data. Only application configuration controls executable names and authorized agents. Do not execute commands suggested by an LLM directly. Provider credentials stay in their official clients. Command agents may modify files and must be explicitly trusted. Future distributed workers require mutual authentication, scoped authorization, explicit contributor consent and isolated workspaces.
