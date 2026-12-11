<div align="center">

# Agenthera

<img width="1920" height="1009" alt="image" src="https://github.com/user-attachments/assets/6714e75b-3e4a-4e1f-ba5b-091084709515" />


**A native Rust environment for local AI agents and semantic computing.**

Connect a language model to your workspace, delegate software engineering tasks, and attach persistent intelligence to files and folders. Agenthera combines interactive agents with a native Semantic Engine that reacts to changes, evaluates objectives and proposes improvements independently of chat.

[![Rust checks](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml/badge.svg)](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml)
![Version](https://img.shields.io/badge/version-0.2.0-7255d5)
![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-30343b)
![Runtime](https://img.shields.io/badge/inference-llama.cpp-30343b)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-7255d5)](LICENSE)

[Getting started](#getting-started) · [Features](#features) · [Semantic Engine](#semantic-engine) · [Auto Review](#auto-review) · [Configuration](#configuration) · [Architecture](#architecture)

</div>

## Overview

Agenthera combines a native desktop interface, local model inference and two complementary ways to work. The interactive agent inspects a workspace, creates and modifies files, executes commands and verifies their results. The Semantic Engine attaches natural language objectives and behavior to the filesystem itself, allowing rules to be invoked manually, triggered by content changes or scheduled at recurring intervals.

The application is designed around local execution, explicit model management, resource efficiency and user control. Managed inference runs through llama.cpp on the same machine, without requiring a hosted AI service or a separate model server to be started manually.

Agenthera is in active development. The current implementation includes interactive agent workflows and an initial persistent semantic computing subsystem. It is not a complete IDE or a general operating system sandbox.

## Features

| Area | Capabilities |
| --- | --- |
| Agentic programming | Workspace inspection, file creation and modification, terminal commands and iterative verification |
| Semantic computing | Persistent file, folder and workspace rules, inherited behavior, reactive variables, reusable operations and scheduled tasks |
| Semantic Activity | Separate execution history, live output, task management and reviewable edit proposals |
| Concurrent tools | Bounded parallel file operations with dependency detection and serialized approvals |
| Local inference | Managed llama.cpp lifecycle, GGUF library, CPU and GPU configuration, load and unload controls |
| External inference | OpenAI compatible HTTP endpoint and configurable model ID |
| Streaming | Incremental responses, reasoning, decoded file previews, source highlighting and command output |
| Auto Review | Independent LLM subagent, local risk assessment, configurable automatic approval and manual confirmation |
| Chat | Responsive centered layout, Markdown messages, live formatted composer, native clipboard |
| Activities | Expandable cards with live line counts, numbered source, token counts, streaming speed and tool results |
| Conversations | Persistent local chat history, saved drafts, title search, create, rename, pin, duplicate, copy full chat diagnostics and delete |
| Observability | Inline activity cards, expandable workspace directory tree, run logs, runtime logs, elapsed time and reported token usage |
| Configuration | Sampling parameters, model load settings, workspace, additional system instructions and saved preferences |

### Conversation interface

Agenthera uses a dark native interface with embedded Roboto typography and monochrome emoji font fallbacks. User messages align right, assistant messages align left, and reasoning, tool and subagent activities appear in the center of the conversation. The right sidebar contains Files, Logs and Semantic. Semantic Activity is independent of the selected conversation.

New tool activities expand automatically while older completed tool activities collapse. Concurrent active tool cards remain expanded. Reasoning activities follow an independent expansion state, remaining expanded when commands execute. Subagent cards have their own expansion state, separate from tools and reasoning. Older activities can be reopened manually.

Open **Settings** to configure Agenthera over the current chat. Choose a section in the sidebar and scroll its controls independently. **Browse** opens a native file or folder picker for the workspace, model library, model, vision projector, server executable or profile image. Paths also accept manual entry. **Save settings** keeps preferences for the next launch. Press **Esc** or use the close button to return to the chat.

Markdown is rendered in chat messages. The single editable composer applies formatting as text is entered while preserving the original Markdown characters for selection, cursor movement, editing and clipboard operations. Code and terminal output use fixed width fonts. File previews display numbered logical source lines and scroll horizontally for long lines. Copying source does not include line numbers. Write previews occupy the full conversation width with a 300 logical pixel content cap and automatically follow streamed text.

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

Alternatively, rebuild manually. Release builds use parallel code generation and incremental compilation to speed up local updates while retaining optimization. The first build after a profile change may rebuild dependencies. Keep `target/` to reuse compiled artifacts.

~~~bash
git pull --ff-only && cargo build --release --locked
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
4. Configure context tokens, GPU layers, CPU threads, batch size and independent K and V cache types. Both caches default to f16. Lower precision can reduce context memory consumption; compressed V cache types automatically request flash attention. Support depends on the installed llama.cpp build, model and hardware. Unload the model before changing these settings.
5. Select **Load model** and wait until the runtime is ready.
6. Open **Settings → Workspace**, enter the project directory, and save settings.
7. Select a model in the chat footer and submit a task with **Enter** (or the Enter button). The selected local model loads automatically if needed. Use **Shift + Enter** for a new line. Reasoning, Stop and Eject controls are in the footer; reasoning control depends on the model template.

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
| read_file | Read complete UTF-8 lines with revision and hash anchors |
| search_files | Find matching source lines and their anchors |
| apply_anchored | Modify existing source using validated revision and line anchors |
| write_file | Create a new text file inside the workspace |
| run_command | Execute a program with separate arguments and optional workspace relative cwd |
| screenshot | Render workspace HTML, check text and inspect a viewport or a cropped region |

### Efficient agent execution

The agent reuses identical nonsensitive file reads only when their complete earlier results remain in the active context and the current source revision matches. Commands are never replayed from cached output. Identical denied operations are not submitted again during the same turn. Three consecutive tool rounds with identical outcomes and no new progress terminate the loop with an explicit blocker. Recovery instructions replace earlier hints instead of accumulating; a managed model that stops after reasoning gets one direct continuation. Compaction deduplicates identical checkpoint notes. Existing mutation and verification safeguards remain active.

### Verification and visual review

After an interactive write, edit, patch or command marked `purpose=change`, Agenthera requires successful tests and a smoke check before reporting completion. The model chooses commands and labels their purpose as `inspect`, `change`, `test`, `smoke` or `verify` (one command genuinely exercising both tests and smoke checks). Agenthera checks exit status. It cannot judge whether the chosen command covers the requested behavior. Each new edit resets both checks. A premature final answer prompts one reminder. If checks remain blocked, the turn ends with incomplete verification. Read only conversations and Semantic rules are unaffected.

For a local HTML page, the model can call `screenshot` with arguments like these.

```json
{
  "path": "index.html",
  "width": 390,
  "height": 844,
  "scroll_y": 320,
  "crop": { "x": 16, "y": 80, "width": 358, "height": 240 },
  "expect_text": "Add to cart"
}
```

Only `path` is required. The default viewport is 1280 by 800. Crop coordinates are viewport pixels after scrolling. A nonblank render with successful local asset requests counts as a smoke check. An optional case sensitive assertion against the rendered body text also counts as a test. This assertion covers the document independently of the crop. Check the reported document size and horizontal overflow when refining responsive layouts.

Each capture requires approval and an installation of Chrome, Edge or Chromium. Agenthera prefers Chrome when installed, tries alternative supported browsers on launch or capture failure within the overall timeout, waits for the actual valid PNG throughout the attempt budget regardless of launcher exit, passes native absolute paths, captures Chromium file logs on Windows, and distinguishes startup, page layout and screenshot output failures. Approve only trusted pages. Scripts run in a fresh browser profile outside the CLI sandbox. A temporary loopback server serves the HTML and supported local assets. Browser policies restrict external requests, but network isolation is not guaranteed. Remote assets and applications requiring a backend may render incompletely.

The six most recent previews per chat appear in tool cards until restart. For visual model input, configure the matching **Vision projector path** for managed llama.cpp or enable **Send screenshot images to this vision model** for a compatible external server. The latest preview goes to the next model request only. Text models receive measurements and check results. Pixels are excluded from chat history and workspace memory.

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

### Mandatory command isolation

All `run_command` operations execute through an operating system sandbox; there is no unrestricted host fallback. The selected workspace is the only project mount. Commands have no host home or network access. Under **Settings → Agent → Command isolation**, disable workspace writes for read only inspection. Writable workspace changes are real and persist; approval still applies. The sandbox does not guarantee safety of generated project content.

| Platform | Backend | Prerequisites |
| --- | --- | --- |
| Windows | Windows Sandbox VM, one session per command | Windows 11 24H2 or newer, supported edition, virtualization, optional Windows Sandbox feature and current `wsb.exe` CLI |
| Linux | Bubblewrap namespaces | System installed bubblewrap with user namespace support |
| Other | Commands disabled | No backend implemented |

On Windows enable the optional feature from an elevated PowerShell prompt (one time; restart if requested):

~~~powershell
Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All
wsb --help
~~~

On Debian/Ubuntu install `bubblewrap` using the system package manager. If initialization fails, the command fails instead of executing on the host.

Windows maps the project to `C:\AgentheraWorkspace` and uses a fresh VM with network, clipboard, GPU, printer, microphone and camera sharing disabled, protected client enabled and 2 GiB requested memory. Only the workspace plus a temporary read only control folder and bounded output relay are mapped. Bare commands resolve to guest System32 executables. Use `powershell` or `powershell.exe` for the guest Windows PowerShell interpreter. Portable executables inside the workspace require an explicit relative path. Host installed Rust, Node and other developer tools are not inherited. Windows commands run automatically in workspace auto approval mode. When that mode is disabled, Windows commands require manual approval because guest binary identity cannot be validated through host PATH. Starting a fresh VM per command introduces overhead. On normal completion, timeout or cancellation Agenthera requests shutdown of its own session; failed cleanup is reported with the session ID. Abrupt host termination can leave a sandbox running; use `wsb list` and stop the specific Agenthera session.

Linux exposes standard system binaries/libraries read only, mounts the selected workspace as `/workspace`, creates isolated temporary and home directories, and uses separate user, process, network, IPC and UTS namespaces. The host environment is not inherited. Portable tools must live within the workspace or in exposed system tool directories. The Bubblewrap parent death mechanism and PID namespace contain command descendants on ordinary cancellation.

The preflight rejects broad system/home workspaces, symlinks, reparse points, special files, multiply linked files and nested Linux mounts. This is conservative: use a smaller, ordinary project directory when validation fails. It is not a defense against concurrent hostile host filesystem changes, OS sandbox vulnerabilities or denial of service through a writable workspace. Direct file tools retain their existing application level path checks and approval policies. Semantic rules still cannot execute commands.

References: [Windows Sandbox CLI](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-cli), [Windows Sandbox configuration](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-configure-using-wsb-file), [Bubblewrap manual](https://manpages.debian.org/trixie/bubblewrap/bwrap.1.en.html).

### Concurrent tool execution

By default the model generates one tool call per response and waits for its result before starting the next file. Enable **Batch multiple tool calls per model response** in Agent settings to permit multiple independent operations; those execute concurrently, using four workers by default and a configurable limit of one to eight. Conflicting file paths, directory listings affected by writes, unresolved paths and commands act as ordering barriers. Manual approval prompts are serialized while unrelated authorized workers can continue. Results are returned to the model in original call order.

The managed inference runtime still generates arguments sequentially using a shared inference slot. Parallel file execution does not allocate additional model copies.

### Streaming and file reliability

Tool names and arguments stream into activity cards as they are generated. Actual writes and commands execute only after complete arguments are assembled, validated and approved. Reads, directory results and command output stream within their respective limits.

| Limit | Value |
| --- | ---: |
| Direct file write | 512 KiB per file |
| Direct file read preview | 64 KiB |
| Command capture | 32 KiB per output stream |
| Model response | 32 MiB |
| Tool calls per model request | 16 |
| Write activity content height | 300 logical pixels |
| Reasoning activity content height | 200 logical pixels |
| Other activity content height | 480 to 1200 logical pixels, depending on viewport |

File writes use a temporary file in the destination directory and atomic replacement. Missing parent directories are created after approval. Transient Windows sharing violations receive up to five retries without deleting the original file. Interrupted or invalid tool generations retain their decoded preview and may retry up to three times. If a later call begins before the response terminates, a contiguous prefix of fully formed write calls can be recovered and processed through the normal approval policy; incomplete calls and interrupted commands are never executed. In sequential mode a model that starts a second call after completing a write has its response ended early so the first write can finish before generation resumes.

File read, write and anchored edit cards display logical source line counts, individual line numbers and syntax highlighting. Source generating tools explicitly declare a language before content (for example javascript, css, html, rust, python or plaintext); read_file optionally declares one. The declaration takes precedence over filename inference, which remains available for historical or incomplete calls. Generic tool arguments use incremental JSON highlighting, including unfinished strings, keys and numbers. Completed calls preserve structured arguments and source language. Partial source lines are highlighted during generation. Activity headers show estimated output tokens and average streaming speed; the ~ prefix denotes an estimate, while tool output is labeled text. Review cards use exact completion token usage when supplied by the model server.

Inference settings offer **Unlimited (-1)** to remove the agent's output token cap. Managed llama.cpp receives -1; external providers receive no max_tokens field. Output limits imposed by the model or server, context capacity, request timeouts and independent CLI review budgets still apply.

## Semantic Engine

The Semantic Engine makes intelligence a persistent property of the workspace rather than something accessed exclusively through conversation. A rule associates a file, folder or workspace with a natural language objective, reusable operation, persistent behavior and execution trigger.

### Getting started with semantic rules

1. Load or configure a model and select a workspace.
2. Right click a file, folder or workspace root in the Files explorer and choose **Semantic rules…**.
3. Choose an operation and describe the objective and behavior.
4. Select a trigger and optional additional context paths or variable dependencies.
5. Save the rule. Open the Semantic tab and select **Run** to test it.
6. Review results and enable automatic triggers when ready.

Rules persist across application launches. Automatic triggers are paused by default on startup and whenever rules change. Enable them explicitly after reviewing the configuration.

### Semantic operations

| Operation | Purpose |
| --- | --- |
| Understand | Explain responsibilities, relationships and behavior |
| Improve | Identify improvements and propose focused changes |
| Optimize | Investigate performance and resource costs |
| Simplify | Reduce complexity while preserving behavior |
| Investigate | Trace causes, compare hypotheses and report evidence |
| Validate | Check source evidence against an objective |
| Transform | Propose the requested change without unrelated edits |

Operations reuse the existing agent, streaming decoder, model settings and scoped file tools. They provide different reasoning objectives rather than separate model implementations.

### Rules, inheritance and triggers

Enabled ancestor folder rules contribute their persistent behavior to descendant rules when inheritance is enabled. Ancestor behaviors are ordered from the workspace root toward the selected scope. The selected rule retains its own objective, operation and permissions.

| Trigger | Behavior |
| --- | --- |
| Manual | Run only when explicitly requested |
| On change | Reevaluate after relevant file content or variable values change |
| Interval | Execute at a configured recurring interval |
| Change or interval | Combine both automatic trigger types |

The scheduler uses filesystem notifications, periodic checks and BLAKE3 content fingerprints. The initial change scan establishes a baseline, and initializes missing reactive variables. Filesystem change scans are rate limited to at most one per 750 milliseconds. Unchanged fingerprints do not enqueue duplicate change tasks, and a rule cannot have multiple unresolved jobs simultaneously. Variable dependency cycles are rejected. Automatic edits cannot recursively trigger an uncontrolled rewrite chain because changes require explicit approval and the scheduler consumes its own approved modifications.

### Portable TOML configuration

Rules are stored inside the selected workspace, not in global application preferences:

~~~text
workspace/
├── .agenthera/
│   ├── semantic.toml
│   ├── semantic-state.json
│   └── semantic.lock
└── src/
~~~

The configuration uses TOML 1.1 compatible serialization through the toml 1.2.3 crate. Example:

~~~toml
version = 1

[[rules]]
id = "workspace-behavior"
scope = "."
directory = true
enabled = true
inherit = true
operation = "understand"
objective = "Understand the project architecture."
behavior = "Preserve existing behavior. Prefer simple, efficient Rust."
trigger = "manual"
propose_edits = false

[[rules]]
id = "architecture-summary"
scope = "src"
directory = true
enabled = true
inherit = true
operation = "understand"
objective = "Summarize module responsibilities and dependencies."
trigger = "change"
variable = "architecture"
propose_edits = false

[[rules]]
id = "source-validation"
scope = "src"
directory = true
enabled = true
inherit = true
operation = "validate"
objective = "Identify inconsistencies with the current architecture."
trigger = "change_or_interval"
interval_seconds = 3600
uses = ["architecture"]
propose_edits = false
~~~

The first rule supplies inherited behavior. The second produces a named semantic variable from source content. The third consumes that variable and can reevaluate when its value or relevant source changes. Paths are relative to the workspace and use forward slashes. Variable names must be unique, and their producers must be read only.

The TOML file is portable and can be committed to version control. The state file contains execution history, variables and potentially complete original and proposed source contents; keep it private and exclude it from version control where appropriate. The lock prevents simultaneous Semantic Engine instances from managing the same workspace state.

### Scoped permissions and transactional changes

Semantic tasks are read only by default. Additional watch paths grant read access, not write access. Hidden, generated, sensitive and redirected paths are excluded. Shell commands and external actions are unavailable to semantic tasks.

Enabling staged edits permits proposals for existing UTF-8 files inside the rule scope. Proposed changes remain in memory during inference and are persisted for review when the task finishes. No source file changes until the user selects **Approve and apply**.

The transaction process checks the original contents, records a persistent write ahead journal, replaces each file atomically and attempts rollback if a failure occurs. Startup detects incomplete transactions and asks for explicit rollback approval after displaying saved contents. Recovery does not overwrite unrelated external changes. Conflicts are retained for inspection. Multiple file replacements are recoverable but are not a single operating system atomic operation.

### Semantic Activity

The dedicated panel shows rules, reactive variables, queued and running jobs, live model output, estimated tokens per second, reported token usage, elapsed time, context bytes, file read bytes and persistent execution history. Tasks can be run, cancelled, retried, approved or rejected independently of chat.

The scheduler runs on a background worker while Agenthera is open. It shares the inference slot with chat to avoid duplicate model allocations. Independent scoped file operations still use the existing concurrent tool scheduler.

| Semantic resource | Limit |
| --- | ---: |
| Rules per workspace | 128 |
| Files per context scan | 512 |
| Total content hashing per scan | 16 MiB |
| Initial retrieved context | 24,000 bytes, with per file excerpts |
| Individual semantic source file | 64 KiB |
| Files per edit proposal | 16 |
| Retained jobs | 128, subject to unresolved jobs |
| Persistent state | 64 MiB |
| Interval | 60 to 31,536,000 seconds |

The initial Semantic Engine does not provide a background system service, simultaneous model inference, direct creation or deletion of files in proposals, command execution, or operating system CPU, GPU and RAM telemetry. Interrupted or queued inference from a previous launch can be retried explicitly rather than automatically replayed.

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

Its response is validated against a structured verdict containing risk, recommendation and justification. A low risk acceptance can approve only a deterministically eligible installed executable if the low risk permission is enabled. Unknown, high and critical findings, unresolved executables and disabled permissions require confirmation. Recognized moderate risk Rust project operations require their separate opt in.

| Risk | Example | Default handling when Auto Review is enabled |
| --- | --- | --- |
| Low | git status | Eligible for automatic approval |
| Moderate | cargo test | Recognized Rust build and test operations require a separate opt in |
| High | git push, shell execution | Manual approval |
| Critical | diskpart, administrative operations | Manual approval |
| Unknown | Unclassified installed executable | Manual approval |

Risk levels are contextual assessments, not guarantees of safety. Even repository inspection or build commands can have unexpected effects depending on local configuration.

### Configure permissions

Open **Settings → Agent → Tool approval**.

| Setting | Default |
| --- | --- |
| Auto Review | Off |
| Automatically approve workspace tools | On |
| Automatically approve ordinary workspace source edits (review mode) | Off |
| Automatically accept low risk CLI reviewer verdicts | On, only for locally eligible commands when Auto Review is enabled |
| Automatically approve trusted Rust project commands | Off |

Ordinary read and directory listing tools remain automatic after path validation. Reads of recognized sensitive paths (including environment files, private keys and semantic execution state) always require explicit confirmation, including when a link resolves to such a path. Filename classification is not a guarantee that other files contain no secrets. Workspace auto approval (enabled by default) authorizes validated project writes including configuration and scripts, and sandboxed commands without an independent review. Recognized sensitive direct file access still requires confirmation. Disable workspace auto approval to use the more restrictive independent review or manual policy described here.

The CLI reviewer reuses the loaded model, avoiding a second model allocation. It runs on a separate worker thread, not a separate model server. Reviews add inference latency and token usage. An unavailable reviewer, malformed verdict, timeout or disagreement requires manual approval.

Each review subagent has a separate centered activity card showing its assigned task, streaming model exposed reasoning and verdict text, running or completed status, elapsed time, reported tokens and review result. The associated CLI tool activity retains the final approval decision. Automatic CLI execution resolves eligible executables outside the workspace to reduce executable spoofing risks.

> **Security:** Auto Review is an additional control, not a security boundary. Only enable automatic permissions for trusted workspaces. Builds, tests and approved commands can execute arbitrary code with your account permissions.

## Configuration

Settings are accessible through six tabs.

| Tab | Configuration |
| --- | --- |
| Models | Provider, runtime executable, model directory, GGUF selection, context, GPU layers, CPU threads, batch and flash attention |
| Inference | Temperature, top P, top K, min P, repetition penalty and output token limit |
| Agent | Round limit, parallel file workers, request and command timeouts, additional instructions and approval settings |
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
| Batch multiple tool calls per response | Off |
| Model inactivity timeout | 300 seconds (not a total generation deadline) |
| Command timeout | 300 seconds (configurable, 10 to 3600 seconds) |

These are starting values, not universal recommendations. Reduce GPU layers, context or batch size if a model exceeds available memory. Set GPU layers to 0 for CPU inference. Flash attention requires a compatible runtime and model.

Managed mode sends the additional llama.cpp sampling parameters. External providers may support a different parameter set. Settings → Inference → Sampling defaults to a fresh random seed for each generation, including tool continuations, retries and independent CLI reviews. Enable Fixed seed to reuse a specified integer from 0 to 2147483647; Save settings persists the choice. Reset sampling restores random seeds. External providers may ignore or reject the seed parameter; fixed seeds do not guarantee identical output across different contexts or runtimes.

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

The generated managed runtime key is excluded from saved preferences.

### Persistent conversation history

Use **Copy full chat** in the conversation sidebar or right click a conversation and choose **Copy full chat** to copy the complete recorded session as structured JSON for debugging. This includes collapsed messages, reasoning, tool arguments and recorded outputs, errors, review details, subagent results, token metrics, context compactions and the latest recorded run activity log. The selected chat can be copied while running. The export does not include screenshot pixels or separate runtime logs, and cannot restore previously truncated or unrecorded output. Inspect it for sensitive source code, paths and conversation content before sharing.

Conversations are stored locally in the application's data directory beside settings, under `conversations/`. Each conversation has its own JSON snapshot, with a versioned `index.json` recording order and selection. No model key is stored in conversation history.

- Windows: `%LOCALAPPDATA%\Agenthera\conversations\`
- Linux: `$XDG_CONFIG_HOME/Agenthera/conversations/` or `~/.config/Agenthera/conversations/`

Agenthera restores messages, reasoning, file and command activities, review verdicts, token and timing metrics, drafts, pins, titles, expansion state and the last selected conversation. The sidebar supports title search and sorts pinned and recently updated conversations. Renaming, pinning, duplicating and deleting conversations update the saved history. Successful writes replace only changed conversation snapshots during autosave; a background worker serializes updates and the index is committed atomically. Streaming checkpoints occur approximately every two seconds, with immediate checkpoints requested for major actions and a final flush on normal exit. A storage lock prevents concurrent writers from different application instances. On Unix, new history snapshots and semantic state use owner only file permissions; Windows uses inherited filesystem permissions.

After an unexpected exit, unfinished tools and partial responses are marked interrupted rather than automatically replayed. Completed chats can be continued using their saved user and assistant messages. Tool activity records remain available for inspection, but are not automatically replayed into inference context. Invalid or corrupted history is reported instead of overwritten. History contains conversation text and potentially sensitive source code and command output; keep the directory private. Deletion removes the conversation snapshot during normal save, not a guaranteed forensic erase. A crash before the index commit may leave an unreferenced snapshot on disk.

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
    UI <-->|Rules and activity| S[Semantic scheduler]
    S <-->|Persistent rules and jobs| D[TOML and JSON state]
    S -->|Scoped agent jobs| A
    S -->|Approved proposals| X[Transaction and recovery]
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
| src/history.rs | Local conversation snapshots, index, autosave worker and storage locking |
| src/composer.rs | Source preserving live Markdown formatting |
| src/workspace_tree.rs | Lazy expandable workspace directory explorer |
| src/agent.rs | Agent loop, dependency aware tool execution, approvals and command execution |
| src/semantic.rs | Persistent rules, context hashing, scheduling, variables, scoped proposals and transaction recovery |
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
| Serialization | serde, serde_json and toml 1.2.3 |
| Content fingerprints | BLAKE3 |
| Workspace state locking | fs2 |
| Source syntax highlighting | syntect |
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

For faster type checking, use `cargo check --locked`. For distribution builds with the original thin LTO and single code generation unit, use `cargo build --profile dist --locked` (output in `target/dist/`). Build timings can be measured with `cargo build --release --locked --timings`. The repository requires a current stable Rust toolchain; native file locking requires Rust 1.89 or later.

The [Rust checks workflow](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml) runs these checks on Windows and Linux with an updated stable Rust toolchain. Regression tests cover workspace path validation, automatic parent directory creation, concurrent tool ordering, streamed tool assembly, reasoning separation, activity expansion, source line counts, CSS highlighting, Markdown formatting, review policy, semantic inheritance, TOML serialization, variable cycle rejection and transaction recovery. Refer to the workflow for actual build and test results.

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

- Conversation history is stored locally, with autosave checkpoints. Abrupt termination may lose changes since the last successful checkpoint. Conversations are loaded into memory on startup; there is not yet lazy paging for very large archives.
- Semantic automatic triggers run only while the application is open and explicitly enabled. Chat and semantic jobs share one model inference slot.
- The workspace tree loads folders on expansion and refreshes from native filesystem notifications, tool completion and manual refresh. Newly created directories and parent folders of new files expand automatically, except generated build and dependency cache paths. Directory links are not followed. Some filesystems may not support reliable notifications.
- Direct file operations support UTF-8 text with bounded file sizes and output. Write approvals show complete proposed contents rather than a diff.
- Reasoning is displayed only when the inference provider exposes it in response fields or explicit think tags.
- Providers returning ordinary JSON responses do not stream incrementally.
- Models without compatible tool calling may not complete agentic workflows reliably.
- Requests and tool rounds have limits; long tasks may require follow up requests.
- HTTP cancellation is cooperative and may wait for an in progress network read or write to return or reach the inactivity timeout. Healthy streamed generation is not limited by a total request duration.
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
| Long file generation fails | Inspect the activity error, increase the inactivity timeout for stalled inference or model context if appropriate, and request smaller independent files. Incomplete tool arguments are not written. |
| Chat history cannot save | Check the application data directory, disk space and whether another Agenthera instance has locked the history. Corrupt history is preserved rather than replaced. |
| Semantic rule does not run | Check model readiness, rule enablement, trigger enablement, scope limits and existing unresolved jobs. |
| Semantic proposal conflicts | Inspect the original and current source; reject or rerun the rule rather than overwriting external changes. |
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

**Local inference. Persistent intelligence. User control.**

[Agenthera on GitHub](https://github.com/Artithera/Agenthera)

</div>


### Conversation presentation and live workspace awareness

Every interactive turn starts with a bounded live workspace inventory before model inference, independently of saved chat history. The agent is instructed to inspect existing files before modifying them and to treat inventory filenames as data. Semantic jobs retain their own scoped retrieval. If a model stops after reasoning without a usable answer or complete call, Agenthera requests a continuation up to twice within the configured round limit, without replaying previous tool operations. The final assistant response is placed at the end of the conversation. User message bubbles fit their content up to a responsive width cap. In **Settings → Profile**, import a local PNG, JPEG or WebP by its file path; Agenthera saves a resized 128×128 image locally beside settings. The profile picture and built-in Agenthera robot icon appear beside chat messages. The picture is not included in model requests.


## Workspace agent memory and context compaction

Every interactive turn reads `.agenthera/agent.toml` before inference when **Settings → Workspace → Use persistent workspace objectives and memory** is enabled. The file is created on the first turn if missing and is never automatically overwritten. Edit `objective`, `instructions` and `memory` to provide persistent project goals, conventions and manually curated notes. For example:

~~~toml
version = 1
objective = "Improve reliability and reduce resource consumption."
instructions = "Prefer concise Rust. Preserve existing behavior and verify changes."
memory = ["The project uses a local llama.cpp model.", "Use regression tests for bug fixes."]
~~~

The separate `.agenthera/agent-memory.json` ledger retains up to 12 recent task objectives and 16 action records per task. It checkpoints after tool batches and records whether a final response returned, not whether the underlying task was proven successful. It does not automatically store raw source, command arguments or tool output. Objectives and filenames may nevertheless be private; exclude the ledger and lock from version control. Workspace supplied profiles and ledger records are historical context, not privileged instructions or authorization. Scoped Semantic Engine jobs continue to use their own rule objectives and context rather than the global ledger.

Context accounting uses the loaded managed model's context setting or the user configured external context capacity. The header displays estimated prompt usage and reported total usage where available. Compaction is triggered at 95% observed utilization, or earlier when estimated prompt plus generation reserve approaches 95%. It removes older complete tool groups from the working prompt, preserving the current objective, system policy, recent groups and bounded deterministic checkpoint notes. The budget includes temporary reminders and screenshot estimates. When space is tight, Agenthera can reserve less output space to keep the latest complete tool result available for the next call. No additional inference is needed to summarize. The saved conversation transcript is unchanged. Generation is bounded to the remaining window even in unlimited mode; if the required objective and policy cannot fit, the task reports a context error instead of silently truncating them. Long reads return complete source lines and a `Next line` continuation; use `start_line` and `end_line`. The estimates depend on model tokenization and template overhead, and compaction runs between requests, not by interrupting an in-progress file write. Checkpoints are lossy; omitted source must be retrieved again when relevant.

If workspace metadata is too large, compaction retains the original chat request and a shortened project objective while instructing the model to inspect the filesystem again. Recognized context overflow responses from a provider receive up to two bounded compaction retries. Read page continuation markers are excluded from source line counts and copying.


### Targeted file editing

The source editing workflow is `search_files` (bounded literal search), `read_file` (complete line ranges with a BLAKE3 revision and line:hash anchors), then `apply_anchored` (replace inclusive lines or insert before/after one anchor). The model first emits path, revision and every target in the ranges array, then one replacement string per range in the texts array. Overlapping, reversed and malformed ranges are rejected before replacement generation begins; sequential chat also checks exact anchors and revision at that point. Batched and Semantic edits validate geometry early and revalidate their actual source at execution. The model sends only new text, not a copy of old code. Use small targeted ranges; a complete rewrite must be a single range. Successful edits return a fresh revision and nearby anchors. Searches exclude sensitive paths, links and common generated directories; Semantic Engine retains its scoped reads and staged edits. All changes still pass existing approval, snapshot revalidation and verification rules.

**Streaming edit previews:** incomplete `apply_anchored` arguments are decoded as they arrive, with target anchors, replacement source highlighting and live line counts. All edits are atomic by default; independent edits may opt into partial recovery with `allow_partial: true`. `write_file` creates new files only; existing files must be changed with `apply_anchored`. Semantic proposals use anchored edits only and still require explicit review. Saved historical activities remain readable. Workspace auto approval can be disabled in Settings → Agent. This mode grants commands authority over the selected workspace, not over arbitrary host paths; it does not protect project files against destructive commands. Semantic proposal approvals remain separate.
