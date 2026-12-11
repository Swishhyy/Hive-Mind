# Where things are

| Folder | What is in it |
| --- | --- |
| `src/ai/` | Reaching an AI: the command-line tools, local and API models, MCP servers |
| `src/team/` | How AIs work together: delegation, scheduling, roles, setup templates, permissions |
| `src/project/` | The folder being worked on: files, Git, GitHub, instructions, memory |
| `src/common/` | Settings types, error codes and the API client |
| `src/desktop/` | The desktop app, one file for each screen |
| `src/server/` | The server the desktop app and other devices talk to |
| `src/commands/` | The `hive-mind` and `hive-mind-api` terminal programs |
| `tests/` | Tests that run the engine from outside |
| `templates/` | The setup offered on first start |
| `packaging/` | The Windows installer and icon |
| `examples/` | Sample settings files, also used by the tests |

Every engine module is also exported from `src/lib.rs`, so it can be used as `hive_mind::cli`
without naming its folder.

Run `cargo test --all-targets` before sending a change.
