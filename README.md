<div align="center">

# Agenthera

**A native Rust desktop app for coding with local language models**

[![Rust checks](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml/badge.svg)](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml)
![Version](https://img.shields.io/badge/version-0.2.0-7255d5)
![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-30343b)
![Inference](https://img.shields.io/badge/inference-llama.cpp-30343b)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-7255d5)](LICENSE)

[Getting started](#getting-started) · [Documentation](https://github.com/Artithera/Agenthera/wiki) · [Troubleshooting](https://github.com/Artithera/Agenthera/wiki/Troubleshooting) · [Contributing](COLLABORATION.md)

https://github.com/user-attachments/assets/bc799443-b68d-42cb-bbde-bffa35a1048a

</div>

Agenthera is a local first coding agent. Point it at a project, connect a language model, and let it inspect source, make targeted edits, run checks, and explain the result. Tool activity and file changes remain visible in the conversation.

Run GGUF models through the managed llama.cpp runtime or connect an OpenAI compatible HTTP server. Agenthera also includes multi agent collaboration, persistent workspace memory, web research, command review, and a rule driven Semantic Engine.

## Highlights

- **Project aware editing:** Read source with revision aware context, and make existing-file changes through streamed live edits that automatically save after validation.
- **Local inference:** Manage llama.cpp runtimes and GGUF models, configure GPU offload, context, MoE options, and automatic inference settings.
- **Agent tools:** Search and inspect files, edit source, run commands, inspect command output, browse public web pages, and work with Git repositories.
- **Team mode:** Strategist, Practicality, and Critic can investigate a task and review meaningful evidence while the lead agent remains responsible for actions.
- **Semantic Engine:** Attach persistent rules to files or folders, evaluate changes, and stage proposed edits for approval.
- **Control and observability:** Review tool activity, configure approvals, inspect runtime logs, and track inference timing and token usage.

Live edits are available on Windows volumes that support [Transactional NTFS](https://learn.microsoft.com/en-us/windows/win32/fileio/transactional-ntfs-portal). A completed live edit is automatically saved after candidate validation and an original file revision check. If the conditional transaction cannot be established, Agenthera refuses to write. Sensitive file reads may still require approval. On Linux, existing source files are read only; `write_file` can still create new files.

## Time and calculations

The agent can call `current_time` and `calculator` during a normal turn, a live edit, or a new file draft. Drafts can continue after receiving a utility result and can make up to eight utility calls. For a new file, `write_file` accepts either complete `content` or an `instruction` describing what to draft. Include any context the draft needs in the instruction.

`current_time` accepts `format` values `local`, `date`, `utc`, `utc_date` and `unix`. The default is `local`. Local formats require the system time zone. The Unix format returns seconds since the Unix epoch.

`calculator` accepts an `expression` string such as `(12 + 3) * 4` or `sqrt(81)`. It supports `+ - * / % ^`, parentheses, the constants `pi`, `e` and `tau`, and common functions including `sin`, `ln`, `log`, `min`, `max` and `pow`. Trigonometric functions use radians. Integer arithmetic uses signed 128 bit values. Decimal and scientific results use double precision. Conversions that would lose integer precision return an error.

For values needed directly in a new file, `write_file` accepts `expand_utilities=true`. In the content, use `{{agenthera:current_time date}}` or `{{agenthera:calculator 6 * 7}}`. Expansion is disabled by default. The tool result includes the values used. An invalid expression or time format prevents the write.

## Getting started

Install Git and [stable Rust](https://rustup.rs/), then clone the repository:

```bash
git clone https://github.com/Artithera/Agenthera.git
cd Agenthera
```

### Windows x64

Install a compatible llama.cpp runtime and launch Agenthera:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend auto
cargo run --release --locked
```

The setup script detects available NVIDIA, AMD, and Intel adapters. CUDA 12.4 supports older NVIDIA GPUs including Pascal; CUDA 13 targets supported newer NVIDIA hardware. Vulkan is available for compatible NVIDIA, AMD, and Intel GPUs. ROCm and SYCL depend on supported hardware, drivers, and operating system. CPU inference remains available.

To install Vulkan alongside an existing CUDA or CPU runtime:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend vulkan -SideBySide
```

### Linux

Install the [native build dependencies](https://github.com/Artithera/Agenthera/wiki/Installation#linux), place or extract llama.cpp under `runtime/`, then run:

```bash
cargo run --release --locked
```

You can skip the managed runtime and [connect an external model server](https://github.com/Artithera/Agenthera/wiki/Models-and-Inference#external-server).

## Your first task

1. Put a compatible GGUF model in `models/`, or configure an external server.
2. Select the model in the top bar. A managed model loads when you send a task.
3. Choose a trusted project folder from the project menu in the top bar.
4. Open files in **Workspace** and ask Agenthera to inspect the project before requesting changes.

The workspace shows the file tree and available agent tools beside source tabs and the agent conversation. Existing-file changes stream into the center editor and save automatically after validation; `write_file` is reserved for new files. Use **History**, **Agents**, and **Models** in the navigation bar to access conversations, run logs, semantic rules, and model controls.

The source editor opens UTF-8 text files up to 512 KiB. Syntax highlighting is available up to 128 KiB. Manual editing and saving require Windows with filesystem transaction support. On other platforms, source tabs are read only.

For example:

> Find the application entry point. Explain what runs at startup, cite the files you read, and leave the source unchanged.

In **Settings → Inference**, Auto can choose the managed model context size or use a token count you enter. The model limit still applies. Changes take effect the next time the model loads.

### Durable context archives and vector retrieval

When a conversation approaches 95% of the configured context window, Agenthera writes the complete prior conversation and structured tool history to a numbered Markdown archive under `.agenthera/contexts/<chat-id>/context#-<chat-name>.md`. The system instructions and current objective remain live; already archived messages are not resent on later turns.

Each archive is chunked and embedded through an OpenAI compatible `/v1/embeddings` endpoint. Normalized float32 vectors and passage line ranges are persisted in the per-chat `vectors.db` index. The `search_context` tool retrieves semantically similar passages by cosine similarity; `read_context` loads exact line ranges from the Markdown source. The vector index can be rebuilt from those archives.

Configure **Vector embedding endpoint** and **Vector embedding model** in **Settings → Inference → Context**. Blank values reuse the chat endpoint and model, which only works when that server exposes a compatible embeddings API. A dedicated local embedding server is recommended when the chat server does not support embeddings. Set `AGENTHERA_EMBEDDING_API_KEY` if the embedding endpoint requires authentication. If archive writing or vector indexing fails, Agenthera does not clear the live conversation context. The Markdown archives stay local to the workspace, but text is sent to the configured embedding endpoint to create and search vectors.

## Safety and permissions

Agenthera's tools can read and modify project files and execute commands. Understand the execution boundary before approving work:

- **Windows:** Commands run as your Windows user with native host access. They are not OS isolated and may access files outside the workspace, credentials, and the network.
- **Linux:** Commands run in an offline Bubblewrap sandbox. Isolation depends on the host's Bubblewrap and kernel support.
- **File tools:** Workspace paths are validated, and tool approvals are configurable.
- **CLI Auto Review:** An independent model reviews command intent and risk. It is an additional review layer, not an operating system security boundary.
- **Browser previews:** HTML previews run outside the command sandbox. Approve only trusted pages; screenshots may contain private information and can be sent to the configured model when vision is enabled.
- **External inference:** Conversation content, retrieved files, tool results, and review requests are sent to the configured inference endpoint. Use an endpoint you trust.

For manual approval, disable automatic workspace tool approval in **Settings → Agent**. On Windows, disable native command execution to use file tools without running host commands. See the [security policy](SECURITY.md) and [approvals and privacy guide](https://github.com/Artithera/Agenthera/wiki/Approvals-and-Privacy).

## Documentation

The README covers the initial setup and essential safety boundaries. Use the [project wiki](https://github.com/Artithera/Agenthera/wiki) for detailed guides:

| Guide | Topics |
| --- | --- |
| [Installation](https://github.com/Artithera/Agenthera/wiki/Installation) | Runtime setup, platform dependencies, updates |
| [Models and inference](https://github.com/Artithera/Agenthera/wiki/Models-and-Inference) | GGUF models, external servers, GPU and MoE settings |
| [Agent workflow](https://github.com/Artithera/Agenthera/wiki/Agent-Workflow) | Context, source inspection, editing, verification |
| [Tool reference](https://github.com/Artithera/Agenthera/wiki/Tool-Reference) | File, command, web, and repository tools |
| [Approvals and privacy](https://github.com/Artithera/Agenthera/wiki/Approvals-and-Privacy) | Permissions, approvals, data handling |
| [Command isolation](https://github.com/Artithera/Agenthera/wiki/Command-Isolation) | Windows host execution and Linux Bubblewrap |
| [Memory and history](https://github.com/Artithera/Agenthera/wiki/Memory-and-History) | Workspace memory and conversation retention |
| [Semantic Engine](https://github.com/Artithera/Agenthera/wiki/Semantic-Engine) | Persistent rules, evaluation, staged changes |
| [Rule configuration](https://github.com/Artithera/Agenthera/wiki/Rule-Configuration) | Rule files, triggers, and configuration |
| [Troubleshooting](https://github.com/Artithera/Agenthera/wiki/Troubleshooting) | Model compatibility, tool calling, runtime failures |
| [Development](https://github.com/Artithera/Agenthera/wiki/Development) | Architecture, builds, tests, diagnostics |

## Integration tests

The browser tests require an installed supported browser. Run them with `cargo test --locked --features browser-tests`.

The local model tests require the managed runtime and a GGUF path in `AGENTHERA_TEST_MODEL`. Run them with `cargo test --locked --features local-model-tests -- --test-threads=1`. To run both groups, use `--all-features` and the same environment variable.

## Contributing and licensing

Read [COLLABORATION.md](COLLABORATION.md) before opening a pull request. Report suspected vulnerabilities privately according to [SECURITY.md](SECURITY.md).

### What the license means for you

Agenthera is licensed under **AGPL-3.0-only**, with additional attribution and branding terms under Section 7. You can use it, study its source, modify it, and share or sell copies. You can keep changes private when you use them privately.

If you distribute Agenthera or a modified build, you must follow the AGPL, including providing the corresponding source for the covered work, preserving required notices, and identifying your changes. If you modify Agenthera to let people interact with that version remotely over a network, AGPL v3 also requires offering those users access to its corresponding source.

The additional terms require accurate origin attribution and make clear that independent derivatives are not official or endorsed builds. They do **not** prohibit commercial use or require royalties, advertising, or prominent branding. The software is provided without warranty to the extent permitted by law. See [LICENSE](LICENSE), [LICENSE-TERMS.md](LICENSE-TERMS.md), and [NOTICE.md](NOTICE.md) for the complete terms.

Third party materials, including [bundled fonts](assets/fonts/README.md), llama.cpp, runtime binaries, and model weights, have their own licenses.


## Computer Use

Agenthera can optionally control the native desktop with screenshots, mouse input and keyboard input. Enable Live desktop to see a continuously refreshed monitor preview and give new directions during a task by typing or using Windows dictation. Desktop control is disabled by default, requires explicit approval, and pressing **Esc** globally revokes control and cancels the active task. See [Computer Use documentation](COMPUTER-USE.md) for setup, privacy and platform support.
