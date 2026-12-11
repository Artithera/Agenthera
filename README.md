# Agenthera

A native Rust desktop workspace for agentic programming. A compact dark interface puts conversations, project context, live agent activity, logs and tool approvals in one window.

## Build

Install stable Rust and run:

    cargo run --release

On Windows the release executable is target/release/agenthera.exe. Linux builds require the native windowing and OpenGL development libraries appropriate to your distribution.

## Connect a model

1. Load a model with tool calling support in LM Studio or another OpenAI compatible local server.
2. Start its HTTP server (LM Studio commonly uses http://127.0.0.1:1234/v1).
3. Open Agenthera Settings and enter the exact model ID, endpoint and project directory.
4. Submit a programming task. Approve file modifications and terminal commands individually.

An optional API key can be supplied in the AGENTHERA_API_KEY environment variable. This build supports HTTP only. Use a trusted local model server; the application sends conversation and tool results to the configured endpoint.

## Architecture

- eframe/egui with Glow: native desktop rendering, no webview or JavaScript.
- serde_json: OpenAI compatible request and response handling.
- ureq: blocking HTTP on an isolated worker thread.
- Standard library channels, threads, filesystem and process APIs for agent tools.

The agent can list directories, read text, request file writes and request executable commands. It continues model/tool exchanges until a final answer, cancellation, error or the 24 round limit. Tool output and individual file sizes are bounded. Logs and token usage reflect actual responses; token usage is cumulative across requests in the current task.

## Current limitations

This initial implementation uses session memory, not durable chat history; responses are displayed after each completed task rather than streamed token by token. The workspace browser shows its root directory. The model must support native OpenAI style tool calls. Cancellation of an in-flight HTTP request is cooperative and may wait for its timeout. File path checks are not an OS sandbox and do not eliminate filesystem race conditions. Approved commands run with the user's permissions; stopping a process does not guarantee that its descendants stop. File write approvals show the full proposed content, not a diff. No bundled inference engine or model is included.

## Checks

    cargo test
    cargo check

The CI workflow checks Windows and Linux builds.
