# Agenthera

A native Rust desktop workspace for agentic programming. A compact dark interface puts conversations, project context, live agent activity, logs and tool approvals in one window.

## Build

Install stable Rust and run:

    cargo run --release

On Windows the release executable is target/release/agenthera.exe. Linux builds require the native windowing and OpenGL development libraries appropriate to your distribution.

## Load a local model

The application root contains `runtime/` and `models/`. Relative runtime and model paths always resolve against that root, independently of the working directory and Cargo's target directory. The default runtime is `runtime/llama-server.exe` on Windows or `runtime/llama-server` on other platforms.

1. On Windows x64, run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend cuda` for the CUDA 12.4 build, or use `-Backend cpu` for the CPU build. The script downloads official llama.cpp archives, verifies their SHA256 digests, and extracts the runtime into the root directory. Use `-Force` to replace an existing installation. Alternatively extract a compatible distribution from the [official releases](https://github.com/ggml-org/llama.cpp/releases) into `runtime/` manually.
2. Put GGUF models in `models/`. Open Settings → Models, scan the library if needed, and select a model. Existing custom absolute paths remain supported; Restore default paths resets to the root directories.
3. Set context size, GPU layers, threads and batch size (set GPU layers to 0 for CPU inference).
4. Click Load model. Agenthera starts and owns the local llama.cpp process, checks readiness and displays runtime logs. Click Unload to stop the process and release memory. It also stops when Agenthera closes.
5. Set your project directory and submit a programming task.

Managed mode uses a random loopback port and a generated API key. It enables Jinja tool calling and does not enable server side tools. Use a recent llama.cpp build with support for the selected model and arguments. A CPU or GPU build is selected by choosing its executable. External HTTP providers remain optional. Settings can be saved locally, excluding the generated API key. Inference and agent behavior have their own settings tabs.

Right click a conversation to rename, pin, duplicate, copy its transcript or delete it after confirmation.

## Conversation interface

Roboto is bundled as the default proportional interface font; code and terminal output retain a fixed width font. Native OS clipboard integration supports copying and pasting text between Agenthera and other applications.

The chat and composer share a centered, responsive column. User messages align right, assistant messages align left, and tool calls and model exposed reasoning appear in expandable centered cards. Tool cards include submitted arguments, actual results and completion status. The composer displays live Markdown formatting in a single editable field, preserving source characters for accurate cursor positioning, selection and clipboard operations; chat messages render CommonMark with tables, lists, headings, emphasis and code blocks. Reasoning appears only when the provider exposes it as a field or explicit think tags. Responses and model exposed reasoning stream incrementally over server sent events. Tool calls are assembled and validated before execution. Providers returning ordinary JSON are supported, but their responses arrive at once.

## Auto Review

Open Settings → Agent → Tool approval and enable Auto Review. Read-only workspace tools remain automatic after path validation. Optional automatic workspace edits are restricted to ordinary source and documentation files; configuration files, scripts, hidden paths and sensitive names require approval. When Auto Review is enabled, each CLI command spawns a separate tool-free review worker with an independent model request. It receives the exact executable, arguments, workspace, current user objective and local risk finding, and returns a structured risk verdict, recommendation and reason. Automatic acceptance requires both the reviewer and local policy to permit it. Invalid verdicts, unavailable inference and timeouts require manual approval. The worker reuses the loaded model instead of loading a second copy; review inference adds latency and token usage. CLI Auto Review classifies executable and argument combinations as low, moderate, high, critical or unknown risk. Low risk inspection commands can be approved automatically; recognized Rust build and test commands require a separate opt in because they can run project code. Shells, arbitrary executables, destructive operations, network commands, external paths and credential access require manual approval. Automatic execution resolves a binary outside the workspace rather than searching the current directory. Review reasons and decisions appear in tool cards and Activity. The global Auto Review switch and automatic source edits and Rust builds are off by default; low risk inspection is enabled when Auto Review is turned on unless separately disabled. Save settings to retain your preferences.

Use automatic permissions only in trusted workspaces. Cargo builds and tests may run arbitrary project and dependency code, and neither the reviewer nor the command runner is an OS sandbox. Unknown actions require manual approval.

## Architecture

- eframe/egui with Glow: native desktop rendering, no webview or JavaScript.
- serde_json: OpenAI compatible request and response handling.
- ureq: blocking HTTP on an isolated worker thread.
- Standard library channels, threads, filesystem and process APIs for agent tools.

The agent can list directories, read text, request file writes and request executable commands. It continues model/tool exchanges until a final answer, cancellation, error or the 24 round limit. Tool output and individual file sizes are bounded. Logs and token usage reflect actual responses; token usage is cumulative across requests in the current task.

## Current limitations

This implementation uses session memory, not durable chat history. The workspace browser shows its root directory. The model must support native OpenAI style tool calls. Cancellation of an in-flight HTTP request is cooperative and may wait for its timeout. File path checks are not an OS sandbox and do not eliminate filesystem race conditions. Approved commands run with the user's permissions; stopping a process does not guarantee that its descendants stop. File write approvals show the full proposed content, not a diff. The llama.cpp executable and GGUF models must be supplied separately; no external model server needs to be started manually in managed mode.

## Checks

    cargo test
    cargo check

The CI workflow checks Windows and Linux builds.
