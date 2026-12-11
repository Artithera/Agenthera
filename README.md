# Agenthera

A native Rust desktop workspace for agentic programming. A compact dark interface puts conversations, project context, live agent activity, logs and tool approvals in one window.

## Build

Install stable Rust and run:

    cargo run --release

On Windows the release executable is target/release/agenthera.exe. Linux builds require the native windowing and OpenGL development libraries appropriate to your distribution.

## Load a local model

1. Download a matching CPU or GPU llama.cpp binary distribution from the [official releases](https://github.com/ggml-org/llama.cpp/releases). Extract the complete archive, including required libraries.
2. Open Settings → Models and select the path to llama-server (llama-server.exe on Windows). Alternatively place the extracted runtime in the runtime directory beside the Agenthera executable.
3. Enter your GGUF model path or scan a model directory. Set context size, GPU layers, threads and batch size.
4. Click Load model. Agenthera starts and owns the local llama.cpp process, checks readiness and displays runtime logs. Click Unload to stop the process and release memory. It also stops when Agenthera closes.
5. Set your project directory and submit a programming task.

Managed mode uses a random loopback port and a generated API key. It enables Jinja tool calling and does not enable server side tools. Use a recent llama.cpp build with support for the selected model and arguments. A CPU or GPU build is selected by choosing its executable. External HTTP providers remain optional. Settings can be saved locally, excluding the generated API key. Inference and agent behavior have their own settings tabs.

Right click a conversation to rename, pin, duplicate, copy its transcript or delete it after confirmation.

## Architecture

- eframe/egui with Glow: native desktop rendering, no webview or JavaScript.
- serde_json: OpenAI compatible request and response handling.
- ureq: blocking HTTP on an isolated worker thread.
- Standard library channels, threads, filesystem and process APIs for agent tools.

The agent can list directories, read text, request file writes and request executable commands. It continues model/tool exchanges until a final answer, cancellation, error or the 24 round limit. Tool output and individual file sizes are bounded. Logs and token usage reflect actual responses; token usage is cumulative across requests in the current task.

## Current limitations

This initial implementation uses session memory, not durable chat history; responses are displayed after each completed task rather than streamed token by token. The workspace browser shows its root directory. The model must support native OpenAI style tool calls. Cancellation of an in-flight HTTP request is cooperative and may wait for its timeout. File path checks are not an OS sandbox and do not eliminate filesystem race conditions. Approved commands run with the user's permissions; stopping a process does not guarantee that its descendants stop. File write approvals show the full proposed content, not a diff. The llama.cpp executable and GGUF models must be supplied separately; no external model server needs to be started manually in managed mode.

## Checks

    cargo test
    cargo check

The CI workflow checks Windows and Linux builds.
