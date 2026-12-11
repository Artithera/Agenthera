<div align="center">

# Agenthera

**A local first, native Rust workspace for autonomous software engineering.**

Connect a language model to your project, delegate programming tasks, and inspect its reasoning, file operations, command execution and verification results in one desktop application.

[![Rust checks](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml/badge.svg)](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml)
![Version](https://img.shields.io/badge/version-0.2.0-7255d5)
![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-30343b)
![Runtime](https://img.shields.io/badge/inference-llama.cpp-30343b)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-7255d5)](LICENSE)

[Getting started](#getting-started) · [Features](#features) · [Auto Review](#auto-review) · [Configuration](#configuration) · [Architecture](#architecture)

</div>

## Overview

Agenthera combines a native desktop interface, local language model inference and an autonomous programming agent. Rather than simply generating code in a chat, the agent can inspect a workspace, create or modify files, execute commands, examine their results and continue working toward the user's objective.

The application is designed around local execution, explicit model management, resource efficiency and user control. Managed inference runs through llama.cpp on the same machine, without requiring a hosted AI service or a separate model server to be started manually.

Agenthera is in active development. The current implementation provides the core agent workflow, not a complete IDE or a general operating system sandbox.

## Features

| Area | Capabilities |
| --- | --- |
| Agentic programming | Workspace inspection, file creation and modification, terminal commands and iterative verification |
| Local inference | Managed llama.cpp lifecycle, GGUF library, CPU and GPU configuration, load and unload controls |
| External inference | OpenAI compatible HTTP endpoint and configurable model ID |
| Streaming | Incremental assistant responses and model exposed reasoning through server sent events |
| Auto Review | Independent LLM subagent, local risk assessment, configurable automatic approval and manual confirmation |
| Chat | Responsive centered layout, Markdown messages, live formatted composer, native clipboard |
| Activities | Expandable tool arguments, command results, review findings and completion status |
| Conversations | Create, rename, pin, duplicate, copy transcript and delete |
| Observability | Inline activity cards, expandable workspace directory tree, run logs, runtime logs, elapsed time and reported token usage |
| Configuration | Sampling parameters, model load settings, workspace, additional system instructions and saved preferences |

### Conversation interface

Agenthera uses a dark native interface with embedded Roboto typography and monochrome emoji font fallbacks. User messages align right, assistant messages align left, and reasoning, tool and subagent activities appear in the center of the conversation. The right sidebar contains Files and Logs only.

New tool activities expand automatically while older tool activities collapse. Reasoning activities follow an independent expansion state, remaining expanded when commands execute. Subagent cards have their own expansion state, separate from tools and reasoning. Older activities can be reopened manually.

Markdown is rendered in chat messages. The single editable composer applies formatting as text is entered while preserving the original Markdown characters for selection, cursor movement, editing and clipboard operations. Code and terminal output use fixed width fonts.

## Getting started

### Requirements

- Git and a current stable Rust toolchain with Cargo.
- Windows x64 or Linux with suitable native graphics and windowing libraries.
- A compatible llama.cpp distribution and GGUF model for managed inference.
- A model that supports OpenAI style tool calling for agentic tasks.
- Sufficient system memory or GPU memory for the chosen model and context size.

Install Rust from [rustup.rs](https://rustup.rs/) and update the stable toolchain if needed.

~~~bash
git clone https://github.com/Artithera/Agenthera.git
cd Agenthera
rustup update stable
~~~

### Windows

Install the inference runtime from the repository root using PowerShell or Git Bash.

**NVIDIA CUDA 12.4:**

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend cuda
~~~

**CPU only:**

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend cpu
~~~

The installer selects compatible official llama.cpp release archives, including rolling binary releases, verifies their SHA256 digests, and installs the executable and required libraries into the root runtime directory. An existing installation is retained unless replacement is explicitly requested.

Build the application:

~~~bash
cargo build --release
~~~

Launch **target/release/agenthera.exe**.

For subsequent updates, double click **build.bat** in the repository root. It checks Git and Cargo, pulls with fast forward only, builds the release, reports success or failure, and pauses without launching the application.

Alternatively, rebuild manually:

~~~bash
git pull --ff-only && cargo build --release
~~~

### Linux

On Debian or Ubuntu, install the native development libraries used by the CI workflow:

~~~bash
sudo apt-get update && sudo apt-get install -y libgl1-mesa-dev libx11-dev libxi-dev libxcursor-dev libxrandr-dev libxkbcommon-dev libwayland-dev
~~~

Extract a compatible [official llama.cpp distribution](https://github.com/ggml-org/llama.cpp/releases) into the root runtime directory. Keep the executable and its dependent libraries together.

~~~bash
cargo build --release
./target/release/agenthera
~~~

The bundled runtime setup script supports Windows x64 only. Linux users supply the runtime separately.

### Load a model

1. Place a compatible GGUF file in the root **models/** directory.
2. Open **Settings → Models** and select **Managed llama.cpp**.
3. Scan the model library if needed and choose a model.
4. Configure context tokens, GPU layers, CPU threads and batch size.
5. Select **Load model** and wait until the runtime is ready.
6. Open **Settings → Workspace**, enter the project directory, and save settings.
7. Submit a task with **Send** or **Ctrl + Enter**.

For an initial test, try:

> Inspect the workspace, create a small Rust program that calculates prime numbers, compile it, execute it, correct any errors, and summarize the results.

Choose **Unload / cancel** in model settings to stop the managed runtime and release its resources. Agenthera also stops its managed runtime when the application closes.

### Directory layout

~~~text
Agenthera/
├── .agenthera-root
├── assets/
│   └── fonts/
├── models/
│   └── your-model.gguf
├── runtime/
│   ├── llama-server.exe
│   └── runtime libraries
├── src/
├── target/
│   └── release/
│       └── agenthera.exe
├── build.bat
├── setup-runtime.ps1
└── Cargo.toml
~~~

The model and runtime directories are relative to the application root, not Cargo's build directory. The root marker lets the executable locate the repository root even when launched from the release directory. Without that marker, the executable directory is used.

Custom absolute paths are supported. Downloaded runtimes and models are not committed to Git.

## Agent workflow

The primary agent sends a model request with the current conversation and available tool definitions. If the model proposes tools, Agenthera validates their arguments, applies the configured approval policy, performs approved operations, and returns their actual results to the model.

This cycle continues until the model produces its final response, the task is stopped, an unrecoverable error occurs, or the configured round limit is reached.

| Tool | Purpose |
| --- | --- |
| list_files | Inspect entries in a workspace directory |
| read_file | Read UTF-8 text from an existing workspace file |
| write_file | Create or replace a text file inside the workspace |
| run_command | Execute a program with separate arguments and optional workspace relative cwd |

File operations resolve relative paths against the workspace root, not a previous command's directory. Absolute paths are also accepted if canonical containment checks confirm that they are inside the workspace; absolute writes require confirmation. write_file creates missing parent directories inside the workspace after the applicable approval, without requiring a separate command. Invalid or external paths remain rejected.

### Command paths

Each command runs in an independent process. The optional cwd argument selects an existing directory relative to the workspace root. Executable paths and CLI arguments are relative to this directory. Installed tools resolve through PATH outside the workspace; explicit executable paths resolve to an absolute file before review and execution. Windows automatically adds the .exe suffix to explicit extensionless paths when needed.

For a nested Rust project, use:

~~~json
{"program":"cargo","args":["run","--release"],"cwd":"project"}
~~~

Alternatively, use the workspace root with a manifest path:

~~~json
{"program":"cargo","args":["run","--release","--manifest-path","project/Cargo.toml"],"cwd":"."}
~~~

To run an existing compiled binary directly:

~~~json
{"program":"./target/release/app.exe","args":[],"cwd":"project"}
~~~

Use the actual binary name, and omit .exe on Unix. Do not include the project directory twice or attempt to persist a directory change through cd. Resolution failures report the exact searched path and working directory. Explicit executable paths remain subject to manual approval under the CLI review policy.

Commands use the current user's permissions and are not sandboxed. Tool call names and arguments stream into activity cards as generated, including decoded file write previews. Actual file writes and commands execute only after complete arguments have been assembled, validated and approved. Independent file operations in the same model response run concurrently (four by default, configurable from one to eight under Agent settings). Conflicting paths, directory listings affected by writes, unresolved paths and commands preserve execution order. Manual approval prompts remain serialized; unrelated workers can proceed while approval is pending. The model receives results in original call order before its next request. Single-slot inference still generates tool arguments sequentially. Directory results and command stdout and stderr are published as they arrive, within output limits. Incomplete streamed calls do not execute. Expanded activities use a viewport responsive scroll area up to 1200 logical pixels tall (110% of viewport height, clamped to 480–1200 pixels) and follow incoming text. Activity headers show cumulative output tokens and average streaming tokens per second, measured from the first to last received fragment. A ~ prefix indicates an estimate (four UTF-8 bytes per token), and tool output is labeled text. Review cards use exact completion usage when reported by the server. Markdown code fences and streamed source previews use syntax highlighting. File read and write cards show logical line counts and numbered source previews; syntax selection uses file names and extensions, with CSS fallback support and partial-line highlighting. Terminal status lines are color coded. If the output token limit interrupts a generation, incomplete calls are discarded and the agent retries the unfinished step up to three times with a larger bounded output budget. Inference settings offer Unlimited (-1), which removes the agent's per-generation token cap (managed llama.cpp receives -1; external providers receive no max_tokens field). Server and model context limits, request timeouts, stream size limits, and independent CLI review budgets still apply.

## Auto Review

Agenthera uses an independent **LLM review subagent** for CLI commands when Auto Review is enabled.

The primary agent proposes the command. A dedicated worker then issues a separate inference request using its own system instructions and context. The review agent receives the exact executable, arguments, working directory, user objective and local risk findings. It has no tools and cannot execute commands.

~~~mermaid
flowchart TD
    A[Primary agent proposes command] --> B[Local policy assessment]
    B --> C[Independent LLM review subagent]
    C --> D{Reviewer and policy agree?}
    D -->|Yes| E[Automatic approval]
    D -->|No or uncertain| F[Request user approval]
    E --> G[Execute command]
    F -->|Approve once| G
    F -->|Deny| H[Return denial to agent]
    G --> I[Return actual result to agent]
~~~

The reviewer considers task relevance, executable identity, argument scope, destructive changes, network transfer, credentials, privilege escalation, persistence, project hooks and arbitrary code execution.

Its response is validated against a structured verdict containing risk, recommendation and justification. A low risk acceptance can approve an unclassified installed executable if the low risk permission is enabled; explicit high and critical findings, unresolved executables and disabled permissions still require confirmation. Recognized moderate risk Rust project operations require their separate opt in.

| Risk | Example | Default handling when Auto Review is enabled |
| --- | --- | --- |
| Low | git status | Eligible for automatic approval |
| Moderate | cargo test | Recognized Rust build and test operations require a separate opt in |
| High | git push, shell execution | Manual approval |
| Critical | diskpart, administrative operations | Manual approval |
| Unknown | Unclassified installed executable | Eligible only with a valid low risk acceptance and the low risk permission enabled; unresolved executables require confirmation |

Risk levels are contextual assessments, not guarantees of safety. Even repository inspection or build commands can have unexpected effects depending on local configuration.

### Configure permissions

Open **Settings → Agent → Tool approval**.

| Setting | Default |
| --- | --- |
| Auto Review | Off |
| Automatically approve ordinary workspace source edits | Off |
| Automatically accept low risk CLI reviewer verdicts | On, effective only when Auto Review is enabled |
| Automatically approve trusted Rust project commands | Off |

Read and directory listing tools remain automatic after path validation. Ordinary source file writes can be automatically approved under a separate local policy. Sensitive names, configuration files, scripts and hidden paths require confirmation.

The CLI reviewer reuses the loaded model, avoiding a second model allocation. It runs on a separate worker thread, not a separate model server. Reviews add inference latency and token usage. An unavailable reviewer, malformed verdict, timeout or disagreement requires manual approval.

Each review subagent has a separate centered activity card showing its assigned task, streaming model exposed reasoning and verdict text, running or completed status, elapsed time, reported tokens and review result. The associated CLI tool activity retains the final approval decision. Automatic CLI execution resolves eligible executables outside the workspace to reduce executable spoofing risks.

> **Security:** Auto Review is an additional control, not a security boundary. Only enable automatic permissions for trusted workspaces. Builds, tests and approved commands can execute arbitrary code with your account permissions.

## Configuration

Settings are accessible through six tabs.

| Tab | Configuration |
| --- | --- |
| Models | Provider, runtime executable, model directory, GGUF selection, context, GPU layers, CPU threads, batch and flash attention |
| Inference | Temperature, top P, top K, min P, repetition penalty and output token limit |
| Agent | Round limit, request timeout, additional system instructions and approval settings |
| Workspace | Project directory and workspace refresh |
| Runtime logs | Managed llama.cpp process status and diagnostic output |
| About | Copyright, origin attribution, license and additional terms |

### Default parameters

| Parameter | Default |
| --- | ---: |
| Context tokens | 4096 |
| GPU layers | 99 |
| CPU threads | Half of available logical parallelism, minimum 1 |
| Batch size | 256 |
| Force flash attention | Off |
| Temperature | 0.2 |
| Top P | 0.95 |
| Top K | 40 |
| Min P | 0.05 |
| Repetition penalty | 1.05 |
| Maximum output tokens | 2048; select Unlimited (-1) to remove the agent cap |
| Maximum tool rounds | 24 |
| Parallel file tools | 4 (1 to 8) |
| Model request timeout | 300 seconds |
| Command timeout | 300 seconds (configurable, 10 to 3600 seconds) |

These are starting values, not universal recommendations. Reduce GPU layers, context or batch size if a model exceeds available memory. Set GPU layers to 0 for CPU inference. Flash attention requires a compatible runtime and model.

Managed mode sends the additional llama.cpp sampling parameters. External providers may support a different parameter set.

### External model server

Select **External server** under Settings → Models and supply the HTTP base URL and model ID. The default external endpoint is:

~~~text
http://127.0.0.1:1234/v1
~~~

Agenthera sends requests to the OpenAI compatible chat completions endpoint. If authentication is required, set the environment variable **AGENTHERA_API_KEY** before starting the application.

The current HTTP client does not support HTTPS. Use trusted local endpoints. When an external server is selected, conversation content, tool results and CLI review requests are sent to that server.

### Saved preferences

Use **Save settings** to retain model paths, sampling parameters, workspace and approval preferences.

- Windows: %LOCALAPPDATA%\Agenthera\settings.json
- Linux: $XDG_CONFIG_HOME/Agenthera/settings.json, or ~/.config/Agenthera/settings.json

The generated managed runtime key is excluded from saved preferences. Conversation history currently remains in memory.

## Architecture

~~~mermaid
flowchart LR
    UI[Native egui interface] <-->|Events and task requests| A[Primary agent worker]
    A <-->|Chat completions and SSE| L[Managed llama.cpp or external HTTP server]
    A --> P[Local review policy]
    P --> R[Independent CLI review worker]
    R <-->|Separate inference request| L
    P --> T[Workspace and CLI tools]
    R --> P
    T -->|Execution results| A
    UI --> M[Runtime manager]
    M -->|Starts and stops| L
~~~

Agenthera separates desktop rendering, model lifecycle, inference, streaming, tool execution and review logic. Background workers and standard library channels keep inference and command execution off the interface thread.

Managed llama.cpp binds to loopback on a dynamically allocated port, uses a generated API key, checks runtime readiness and exposes the selected model under a local alias. The runtime manager owns the process lifecycle.

### Source modules

| File | Responsibility |
| --- | --- |
| src/main.rs | Application entry point and native window |
| src/ui.rs | Conversation interface, settings, activity timeline and dialogs |
| src/composer.rs | Source preserving live Markdown formatting |
| src/workspace_tree.rs | Lazy expandable workspace directory explorer |
| src/agent.rs | Agent loop, tools, approval handling and command execution |
| src/stream.rs | Incremental response decoding and tool call assembly |
| src/runtime.rs | GGUF discovery, preferences and managed inference process |
| src/review.rs | Deterministic permission and CLI risk policy |
| src/review_agent.rs | Independent LLM risk assessment and verdict validation |

### Technology

| Component | Implementation |
| --- | --- |
| Language | Rust |
| Desktop rendering | eframe / egui with Glow |
| Inference | llama.cpp |
| HTTP | ureq |
| Serialization | serde and serde_json |
| Markdown | egui_commonmark and pulldown-cmark |
| Runtime authentication randomness | getrandom |
| Concurrency | Standard library threads, channels and atomic cancellation |
| Filesystem notifications | notify 9 |

No browser based frontend, JavaScript runtime or webview is required.

## Development

Run the application directly:

~~~bash
cargo run --release
~~~

Run regression tests and compilation checks:

~~~bash
cargo test
cargo check
~~~

The [Rust checks workflow](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml) runs these checks on Windows and Linux with an updated stable Rust toolchain. Tests cover workspace path validation, tool schemas, runtime paths, streamed tool assembly, reasoning separation, activity expansion, Markdown formatting and review policy behavior.

### Runtime maintenance

Close or unload the managed runtime before replacing it.

Inspect the selected CUDA release without downloading archives:

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend cuda -ResolveOnly
~~~

Replace the existing runtime:

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend cuda -Force
~~~

Use the Release parameter to select an explicit upstream build tag. Previous runtime files are retained in a backup directory during replacement.

## Current limitations

- Conversations are not yet persisted between application launches.
- The workspace tree loads folders on expansion and refreshes from native filesystem notifications, tool completion and manual refresh. Newly created directories and parent folders of new files expand automatically, except generated build and dependency cache paths. Directory links are not followed. Some filesystems may not support reliable notifications.
- Direct file operations support UTF-8 text with bounded file sizes and output. Write approvals show complete proposed contents rather than a diff.
- Reasoning is displayed only when the inference provider exposes it in response fields or explicit think tags.
- Providers returning ordinary JSON responses do not stream incrementally.
- Models without compatible tool calling may not complete agentic workflows reliably.
- Requests and tool rounds have limits; long tasks may require follow up requests.
- HTTP cancellation is cooperative and may wait for an in progress request to return or time out.
- Stopping a command does not guarantee termination of all descendant processes.
- Filesystem validation, local risk rules and AI review do not provide operating system isolation.
- Runtime binaries and GGUF model weights must be acquired separately.

## Troubleshooting

| Problem | Resolution |
| --- | --- |
| No model found | Place a GGUF file in models/, confirm the model library path, and select Scan. |
| Runtime fails to load | Inspect Runtime logs and verify the executable, dependent libraries, model compatibility and available memory. |
| GPU memory exhausted | Reduce GPU layers, context tokens or batch size; use CPU inference if necessary. |
| Tool calls do not work | Choose a model and runtime that support native OpenAI style tool calling. |
| Auto Review requests approval | Inspect the risk findings and reviewer justification; confirm that the relevant permission is enabled. |
| Build fails | Update stable Rust, check the compiler error and inspect the CI workflow. |
| Runtime installer cannot find a binary | Use ResolveOnly or specify an upstream build tag with Release. |

## Collaboration and security

Contributions, bug reports and focused feature proposals are welcome. Read the [collaboration guide](COLLABORATION.md) for development conventions and pull request expectations. Report vulnerabilities privately using the [security policy](SECURITY.md).

## License

Copyright (c) 2026 Artithera and Agenthera contributors.

Agenthera is licensed under the GNU Affero General Public License, version 3 only (AGPL-3.0-only), with [additional terms under Section 7](LICENSE-TERMS.md). Commercial use, modifications, forks and redistribution are permitted subject to the license, including its corresponding source requirements.

Preserve the copyright and origin attribution in [NOTICE.md](NOTICE.md). Clearly identify modified versions and distinguish independent branding from official Agenthera releases. See the [branding policy](BRANDING.md).

The [LICENSE](LICENSE) file contains the unmodified AGPL v3 text. Separate third party components retain their own licenses.

## Third party components

llama.cpp and model weights are distributed independently under their respective terms. Agenthera bundles Roboto Regular and Bold under the Apache License, Version 2.0; attribution and the license are available in [assets/fonts](assets/fonts/README.md).

Consult each dependency and model's license before redistribution.

---

<div align="center">

**Local inference. Autonomous execution. User control.**

[Agenthera on GitHub](https://github.com/Artithera/Agenthera)

</div>


## Semantic Engine

Right click a file, folder or workspace root in Files and choose **Semantic rules**. Set an operation, objective, inherited behavior, trigger and optional read-only dependencies. The Semantic tab shows independent jobs, streaming output, approximate generation speed, token usage, context and read byte counts, variables and durable execution history. Rules are stored in `.agenthera/semantic.toml`; job history and pending edit contents are stored locally in `.agenthera/semantic-state.json` (exclude this file from version control if source contents are private). A workspace lock prevents two Semantic Engine instances from writing the same state.

Manual, content change, interval and combined triggers are supported. Automatic triggers require explicit enablement every application session and after editing or externally changing TOML. The scheduler uses filesystem notifications with periodic hash checks and bounded BLAKE3 fingerprints. Variables are read-only operation results with named dependencies; cyclic dependencies are rejected. Ancestor behaviors inherit into descendant rules. Each rule has an explicit file or directory scope; additional context paths are read-only. Context is bounded to 512 files, 16 MiB hashing, and a 24 KiB initial prompt. Chat and Semantic Engine share one inference slot to avoid competing for local model memory; independent file operations still use the existing concurrent tool scheduler.

Semantic runs cannot execute commands, read hidden/sensitive paths or follow redirected paths. Edit-enabled rules stage up to 16 existing UTF-8 files, with a complete before/after review and explicit approval. No autonomous direct mutations occur. Applying a proposal validates original content, persists a write-ahead journal, atomically replaces each file and attempts rollback on failure or interrupted startup without overwriting unrelated changes. Multi-file transactions are recoverable, not OS-level atomic; external processes can still race with filesystem operations. New file creation and deletion are not supported by semantic proposals yet. A cancelled or interrupted inference is not replayed automatically. The scheduler runs while the app is open; the managed model must be available. Resource metrics measure context and file bytes rather than OS CPU/GPU/RAM telemetry.

File activity line counts preserve decoded source even when a generation is rejected; numbered source lines scroll horizontally rather than wrapping. Direct chat writes support up to 512 KiB per file (read previews remain bounded at 64 KiB), with limited retries for malformed or interrupted streamed tool calls and transient Windows sharing violations. Incomplete tool arguments are never executed. Semantic staged proposals retain their separate 64 KiB limit.
