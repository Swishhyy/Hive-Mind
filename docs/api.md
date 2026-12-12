# API-first architecture

Desktop clients communicate with the same authenticated HTTP service as remote clients. The desktop can start a sibling server executable on loopback with a generated token or connect to a remote HTTPS endpoint. The hive-mind-api binary is an API client; the existing hive-mind CLI remains a direct-engine debugging tool. Do not use it against a live server's data.

The server reads server.json if present (see examples/server.json). User tokens come from environment variables; admin uses HIVE_API_TOKEN. Project roles are owner, developer and viewer. Only the server administrator can change executable/provider configuration or directly invoke MCP. The default project uses the server working directory; named projects use projects/<id>. Project locks serialize writes/execution in each project; a global semaphore bounds simultaneous project operations. This is logical separation, not an operating-system sandbox. Do not grant untrusted users access to projects with command-based agents or tools.

All endpoints except GET /health require a bearer token. GET /v1/projects lists permitted projects. Below are relative to /v1/projects/{id}:

- GET assistants
- GET/PUT config (write: administrator)
- POST chat: assistant, objective
- GET runs; POST runs: assistant, objective
- GET runs/{run}
- POST runs/{run}/execute: explicit approval, background execution
- DELETE chats/{key}: removes one of your saved chats for good. PUT sections also keeps `archived` (chats put away) and `always` (vaults every chat reads)
- POST memory/search: query
- POST memory/learn: agent, and either folder (a project on the server, read only; Claude or Codex AIs) or chat ({with, thread}); optional vault to add to. Returns a turn to poll with GET turns/{turn}, which names the vault when done (administrator)
- POST turns/{turn}/go, /pause or /stop: approve a plan, start no further part, or end the reply
- GET chats/{key}/handoff and summary: a chat, or your last 24 hours, as Markdown
- GET worktrees; POST worktrees: remove a worker checkout (administrator)
- GET/POST plugins: imported skills and MCP servers; update, roll back, switch off or remove (administrator to change)
- GET tools (owner)
- POST mcp: server, optional tool, arguments, approved (administrator)
- POST mcp/status: approved; whether each added server answers: connected, disconnected, error, or unknown for a kind that cannot be checked (administrator)
- POST turns: with, message, thread, and optionally files, a list of name and base64 data (pictures or text, up to 5, 8 MB each, 15 MB together)

For remote users configure TLS via a reverse proxy. Local server lifecycle/reconnect, account management UI, distributed worker protocol remain unfinished. Multiple server processes must never use the same workspace concurrently.

The server acquires an OS file lock so a second server cannot open the same workspace. Non-admin users cannot execute projects configured with command agents; those require additional isolation before sharing.

## Beta testing

The desktop can remember a local connection through the OS keyring, where available. If unavailable, manually copy the connection details. Local processes remain active when the GUI closes. For a stale saved connection, use Start new local session after confirming the old server is stopped. The server log is .hive/server.log.

Failed/blocked tasks may be retried using POST runs/{run}/execute?retry_failed=true; successful tasks are retained. Chat now persists a bounded per-user, per-assistant history in the project. It is not shared with other users.

The Beta build GitHub Actions workflow compiles and tests Windows/Linux builds and uploads binaries. It runs on relevant pushes to main or on manual request. Run cargo test --all-targets locally to test with the mock inference endpoint.
