# Desktop and headless deployments

One Rust core powers three binaries:

- hive-mind-gui: native desktop window; launch run.bat or run.sh with no arguments.
- hive-mind: CLI for scripts; launch with command arguments.
- hive-mind-server: authenticated headless HTTP API; build with no desktop dependencies.

Rust is required to build from source. Linux desktop builds may need system windowing and graphics development packages. Launch failures produce HM-1001 and .hive/build.log; runtime failures are recorded in .hive/errors.log. On Linux a popup requires zenity/kdialog or the desktop app's own dialog; headless machines log to stderr.

Error categories: HM-1001 startup/build, HM-1002 configuration, HM-1003 storage, HM-2001 provider, HM-2002 task, HM-3001 tool, HM-9001 panic.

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

## Automatic dependency checks

Source launchers check Rust/Cargo and offer to install missing prerequisites with explicit yes/no confirmation. Windows uses winget for Rustup and Visual C++ Build Tools. Linux supports apt, dnf and pacman desktop development packages; macOS offers the Apple Command Line Tools installer. Git and Ollama are optional and may be declined if connecting to a remote server. Required installs declined or unsuccessful end with HM-1001 and diagnostic logs. No dependency is installed without confirmation. On unattended launches missing required dependencies fail instead of installing silently.

## Startup modes

| Command | Behavior |
| --- | --- |
| run.bat / ./run.sh | Combined mode: build the desktop and bundled backend, then automatically start or reconnect to the local server. |
| run.bat --server / ./run.sh --server | Headless server only, without GUI libraries or desktop compilation. |
| run.bat --client / ./run.sh --client | Desktop client only; no local server is started and local-server controls are hidden. |

Server mode requires HIVE_API_TOKEN (at least 24 characters); the launchers prompt if it is missing and the session supports interactive input. For remote clients, configure a TLS reverse proxy and HIVE_BIND as appropriate; the default loopback binding is intentionally not publicly exposed. Client mode can optionally use HIVE_API_URL and HIVE_API_TOKEN from its environment to connect automatically. The standalone CLI remains available through cargo run --release --no-default-features --bin hive-mind -- COMMAND and the API CLI via hive-mind-api.
