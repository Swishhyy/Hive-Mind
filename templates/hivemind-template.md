# Hive Mind setup

A Hive Mind setup. To use it: Settings > Advanced > Import a setup.

**Only use templates from people you trust.** Their instructions are given to your AIs.

## AIs

- **local**: Local model (Ollama), qwen3.5:4b (orchestrator)
- **claude**: Claude Code, sonnet (coder, orchestrator)
- **chatgpt**: ChatGPT (Codex) (reviewer, coder)

## Setup data

```json hivemind
{
  "hivemind_template": 1,
  "name": "Hive Mind setup",
  "ais": [
    { "name": "local", "uses": "ollama", "model": "qwen3.5:4b", "roles": ["orchestrator"], "at_once": 1 },
    { "name": "claude", "uses": "claude", "model": "sonnet", "roles": ["coder", "orchestrator"], "at_once": 1 },
    { "name": "chatgpt", "uses": "codex", "roles": ["reviewer", "coder"], "at_once": 1 }
  ],
  "team": {
    "preferred": { "orchestrator": "local", "coder": "claude", "reviewer": "chatgpt" },
    "orchestrator_reviews": false,
    "follow_ups": 1
  }
}
```
