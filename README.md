# OpenCodex

An open-source, local coding-agent workspace, modeled on the look and workflow of the Codex desktop app and built from scratch in Rust.

OpenCodex runs one small binary on your computer, serves a local web UI, and lets an AI agent read, edit, and run code inside the project folders you choose. Conversations, project settings, and diffs stay on your machine. Only model requests leave your machine, and they go to the provider in Settings. A fresh install points at a free third-party gateway (see [Model provider](#model-provider)), so set your own provider before your first message if you do not want that.

![OpenCodex screenshot](docs/screenshot.png)

> **Not affiliated with OpenAI.** OpenCodex is an independent, clean-room project. It contains no OpenAI source code, fonts, or assets, and it is not endorsed by OpenAI. "Codex" is referenced only to describe the kind of app this project is inspired by.

## Features

- **Local coding agent** with streaming responses and a real tool loop: list files, search files, read, write, edit, and delete files, and run shell commands.
- **Projects and threads** in a desktop-style sidebar: add folders, switch threads, search threads, group threads by project, and see active tasks at a glance.
- **Approval controls**: commands and file deletes ask for approval by default. Approve or deny inline. File edits inside the project run without prompts. A "Full access" mode removes prompts for a thread.
- **Git review built in**: an Unstaged / Staged diff viewer with line numbers, per-file stage, unstage, revert, and stage-all actions, plus a Commit dialog and one-click Git initialization for folders that are not repositories yet. Git actions are limited to the selected project folder, even when that folder sits inside a larger repository.
- **Integrated terminal pane** for running commands in the project folder without sending them to the model.
- **Any OpenAI-compatible provider**: set the base URL, optional API key, and model in Settings. Model list and custom model names work from the composer.
- **Local-only security defaults**: the server listens on `127.0.0.1`, rejects non-loopback `Host` and `Origin` headers, and confines file tools to the project folder (absolute paths, `..`, `.git` in any letter case, and symlinks are rejected; listings and searches never follow symlinks).
- **Dark and light themes**, responsive layout with a mobile drawer, keyboard-friendly composer (`Enter` sends, `Shift+Enter` adds a new line, `Cmd/Ctrl+K` focuses thread search).
- **Single binary, no frontend build step**: the UI is plain HTML, CSS, and JavaScript embedded in the Rust binary.

## Quick start

Requirements: a stable Rust toolchain (edition 2021) and `git` on your `PATH`. Build from source:

```bash
git clone https://github.com/Developer-source-open/opencodex.git
cd opencodex
cargo run --release
```

OpenCodex prints its local URL, opens your browser, and listens on `http://127.0.0.1:4310`.

```text
OpenCodex 0.1.0
Local:    http://127.0.0.1:4310
Data:     /path/to/your/data/folder
Press Ctrl+C to stop.
```

### Command line and environment

| Option / variable | Effect |
| --- | --- |
| `--port <PORT>` / `OPENCODEX_PORT` | Port to listen on (default `4310`). |
| `--no-open` / `OPENCODEX_NO_OPEN=1` | Do not open the browser on start. |
| `OPENCODEX_DATA_DIR` | Folder for settings, projects, and threads. Defaults to the platform data folder for `dev.OpenCodex.OpenCodex`. |
| `-h`, `--help` / `-V`, `--version` | Show help or version. |

`cargo test` runs the unit tests for the diff parser, file tools, path confinement (including symlink and `.git` cases), Git project-folder scoping, and title/changes helpers.

## Using OpenCodex

1. **Add a project**: click **Add project**, browse to a folder, and choose **Use this folder**. OpenCodex never reads or writes outside that folder when using its tools.
2. **Pick a model provider**: open **Settings** and set the base URL, API key (if your provider needs one), and default model.
3. **Start a thread**: describe a task in the composer. The agent streams its answer, calls tools, and shows each tool call with status, duration, and expandable output.
4. **Approve or deny**: when the agent wants to run a command or delete a file in Default permissions mode, an approval card appears in the thread. Nothing runs until you choose **Approve**.
5. **Review and commit**: open **Review** to inspect unstaged or staged diffs, stage, unstage, or revert files, then use **Commit** to write a commit. If the folder is not a Git repository, Review offers to initialize one.
6. **Use the terminal**: open **Terminal** to run commands manually in the project folder.

### Model provider

The default configuration points at a free, keyless OpenAI-compatible gateway:

- Base URL: `https://nitrogen-cloud.vercel.app/v1`
- Model: `nitrogen-auto`

That gateway is a third-party service with no uptime or privacy guarantee. For regular work, point Settings at a provider you control, for example `https://api.openai.com/v1` or a local server such as Ollama or LM Studio. Tool calling must be supported by the model you choose for the agent loop to work. The model picker in the composer loads models from `GET {base_url}/models`; you can also type any model name.

API keys are stored in `settings.json` inside your OpenCodex data folder with owner-only permissions on Unix (`0600`). The key is never shown again in the UI after saving.

## Agent tools

| Tool | What it does | Prompt in Default mode? |
| --- | --- | --- |
| `list_files` | Lists files and folders inside the workspace, skipping heavy folders such as `.git`, `node_modules`, and `target`. | No |
| `search_files` | Case-insensitive text search across workspace files with file and line numbers. | No |
| `read_file` | Reads a UTF-8 text file, optionally a line range, with numbered lines. | No |
| `write_file` | Creates a file or replaces its full contents; creates parent folders as needed. | No |
| `edit_file` | Replaces an exact text snippet in a file (unique match, or `replace_all`). | No |
| `delete_file` | Deletes a file inside the workspace. | Yes |
| `run_command` | Runs a shell command in the workspace root with a timeout (120 s default, 600 s max). On timeout or Stop, the command's whole process group is killed. | Yes |

Permission modes:

- **Default permissions**: commands and file deletes need your approval; file edits and reads run directly.
- **Full access**: everything runs without prompts. Use it only in projects you trust.

## Security and privacy

- **Local binding**: the HTTP server binds to `127.0.0.1` only. Requests with a non-loopback `Host` header or a non-loopback `Origin` header are rejected, there is no CORS, and the UI is served with a restrictive Content-Security-Policy.
- **Workspace confinement**: tool paths are resolved relative to the project folder. Absolute paths, `..` segments, `.git` changes (any case), and symlinks are rejected, including dangling links; directory listings and searches skip symlinks. Git review, stage, revert, and commit commands run inside the project folder and are limited to its files, so a project nested in a larger repository does not touch files outside it. The OpenCodex data folder cannot be added as a project.
- **No telemetry**: OpenCodex contains no analytics and sends no data anywhere except the model provider you configure.
- **No built-in sandbox**: shell commands run with your user account and permissions inside the project folder. The agent can run any command you approve, and a command can reach anything your user account can reach. Review commands before approving, and keep Full access for trusted projects only.
- **Local single-user app**: there is no login or authentication. Do not expose the port to a network or the internet.
- **Secrets on disk**: the optional API key is stored unencrypted in `settings.json` with owner-only permissions. Conversations are stored as JSON files in the data folder.

## How it works

```text
opencodex/
├── Cargo.toml
├── src/
│   ├── main.rs       CLI, server startup, browser launch
│   ├── api.rs        axum routes, local request guard, SSE, static assets
│   ├── agent.rs      streaming agent loop, tool execution, approvals
│   ├── provider.rs   OpenAI-compatible streaming client and model list
│   ├── tools.rs      workspace tools and path confinement
│   ├── git.rs        git CLI wrapper, unified diff parser, stage/commit
│   ├── models.rs     shared data types
│   ├── state.rs      in-memory runtime state and event broadcast
│   └── store.rs      JSON persistence for settings, projects, threads
└── web/
    ├── index.html    app shell and SVG icon sprite
    ├── styles.css    dark and light themes, responsive layout
    └── app.js        SPA logic, markdown renderer, SSE client
```

The Rust binary embeds the web assets with `include_str!` and serves them from the local server. Thread events stream to the UI over Server-Sent Events. Data is stored as plain JSON files:

- `settings.json` — provider URL, API key, default model, permissions, theme
- `projects.json` — added project folders
- `threads/<id>.json` — messages, tool calls, and model history per thread

## Limitations

- OpenCodex is a single-user local tool, not a hosted or multi-user service.
- Agent prompts are sent to your configured provider; local models work only if they are OpenAI-compatible and support tool calling.
- Conversation history is stored as JSON without encryption or automatic pruning; compact or delete old threads if needed.
- The built-in terminal is a command runner with captured output, not an interactive PTY.
- Long-running commands time out after 120 seconds by default. On timeout or Stop, OpenCodex kills the command and every process it started in its process group; processes that detach into a new session are outside its reach.
- Developed and tested on macOS. The code uses cross-platform Rust crates and the `git` CLI, but Windows and Linux are not tested yet.

## Contributing

Issues and pull requests are welcome. Keep changes focused. Run `cargo test` and `cargo build` before opening a pull request. By contributing, you agree that your contributions are licensed under the MIT License.

## License

MIT © 2026 OpenCodex contributors. See [LICENSE](LICENSE).
