# Desktop and headless deployments

One Rust core powers three binaries:

- hive-mind-gui: native desktop window; launch hive-mind-gui with no arguments.
- hive-mind: CLI for scripts; launch with command arguments.
- hive-mind-server: authenticated headless HTTP API; build with no desktop dependencies.

Rust is required to build from source. Linux desktop builds may need system windowing and graphics development packages. Desktop startup failures use HM-1001. Runtime failures are recorded in .hive/errors.log. On Linux a popup requires zenity/kdialog or the desktop app's own dialog; headless machines log to stderr.

Error categories: HM-1001 startup/build, HM-1002 configuration, HM-1003 storage, HM-2001 provider, HM-2002 task, HM-2003 provider executable unavailable, HM-2004 provider sign-in required, HM-3001 tool, HM-9001 panic.

## API

Set HIVE_API_TOKEN to a strong random secret (at least 24 characters); HIVE_BIND defaults to 127.0.0.1:8787. The API is plain HTTP; use a TLS reverse proxy or private network for remote access. Never expose it unauthenticated. Do not run desktop, CLI and server against the same active workspace concurrently.

- GET /health (public health check)
- GET /v1/assistants
- POST /v1/runs with {"assistant":"team","objective":"..."} (creates a plan)
- GET /v1/runs/{id}
- POST /v1/runs/{id}/execute (explicitly approves and starts background execution)

Except health, supply Authorization: Bearer <token>. One active operation at a time per server prevents workspace collisions. Restarted tasks must be resumed explicitly.

Build: docker build -t hive-mind .
Run: docker run --rm -p 127.0.0.1:8787:8787 -e HIVE_API_TOKEN -v hive-data:/data hive-mind

Configure inference endpoints in /data/hive.json. Container localhost is not the host; use an appropriate reachable Ollama endpoint or network service. Do not bake API credentials into images. The container intentionally ships no external agent binaries.

The desktop currently supports chat, plans, execution and resume, assistant inspection, memory searches, tool discovery and approved MCP calls, and a JSON configuration editor. It is not yet a full production UI with live per-agent messaging, account setup, remote-server desktop client or automatic conflict resolution.

## Startup modes

- Open Hive-Mind with no flags to select local, remote client, or server mode.
- Use `--client` to open the remote client directly.
- Use `--server` to run the API directly with a configured `HIVE_API_TOKEN` and optional `HIVE_BIND`.

The Windows installer includes a single application executable. Start menu launches use a workspace under `%LOCALAPPDATA%/Hive-Mind/Workspace`.

## Where the desktop app keeps your data

Chats, settings and notes live in one folder per user, so updates and reinstalls keep them: `%LOCALAPPDATA%\Hive-Mind\Workspace` on Windows, `~/.local/share/hive-mind/workspace` on Linux (or under `XDG_DATA_HOME`), and `~/Library/Application Support/Hive-Mind/Workspace` on macOS. A folder that already contains `hive.json` is used instead when the app is started there, and `HIVE_WORKSPACE` overrides both. A message is saved as soon as it is sent, even if no reply arrives.
