<div align="center">

# Agenthera

**A Rust desktop app for coding with local language models**

[![Rust checks](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml/badge.svg)](https://github.com/Artithera/Agenthera/actions/workflows/ci.yml)
![Version](https://img.shields.io/badge/version-0.2.0-7255d5)
![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-30343b)
![Runtime](https://img.shields.io/badge/inference-llama.cpp-30343b)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-7255d5)](LICENSE)

[Get started](#getting-started) · [Wiki](https://github.com/Artithera/Agenthera/wiki) · [Troubleshooting](https://github.com/Artithera/Agenthera/wiki/Troubleshooting) · [Contribute](COLLABORATION.md)


https://github.com/user-attachments/assets/bc799443-b68d-42cb-bbde-bffa35a1048a



</div>

Agenthera lets a model work directly with a project folder. Ask it to trace a bug, change a function, or check a local web page. You can inspect the files it read, the edits it made, and the output of each check in the conversation.

Run a GGUF model locally with llama.cpp or connect to a compatible HTTP server. For recurring work, attach a [semantic rule](https://github.com/Artithera/Agenthera/wiki/Semantic-Engine) to a file or folder. A rule can review changes while the app is open and stage edits for your approval.

## Getting started

Install Git and [stable Rust](https://rustup.rs/). Choose a model that supports tool calls. Model weights and the inference runtime are separate downloads.

~~~bash
git clone https://github.com/Artithera/Agenthera.git
cd Agenthera
~~~

**Windows x64** · From PowerShell, install a runtime and launch the app. Automatic installation detects NVIDIA, AMD and Intel adapters. Vulkan is recommended for AMD Radeon RX 6000 (including RX 6700 XT) and Intel GPUs; it also works on compatible NVIDIA cards. CUDA 12.4 remains available for older NVIDIA GPUs including Pascal, CUDA 13 for supported newer GPUs, and ROCm or SYCL for supported hardware and drivers. CPU remains available.

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend auto
cargo run --release --locked
~~~

To install the Vulkan runtime beside an existing CUDA or CPU installation:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./setup-runtime.ps1 -Backend vulkan -SideBySide
```

Select the installed backend under **Settings → Models** (or browse to a custom server). In **Inference → GPU devices**, leave the device IDs blank for automatic placement, or enter the exact IDs shown in **Runtime logs** after a load, for example `Vulkan0` or `Vulkan0,Vulkan1`. Select CPU to disable GPU offload. Enable Auto inference or choose GPU layers and context manually. Update GPU drivers if no devices are detected; ROCm support depends on the exact GPU and OS, not just the AMD brand. No backend can guarantee every GGUF architecture, quantization or optional inference feature works; disable unsupported MTP or flash attention options or try another backend.

**Linux** · Install the [native build dependencies](https://github.com/Artithera/Agenthera/wiki/Installation#linux) and extract llama.cpp into `runtime/`. Run `cargo run --release --locked`.

Already running a model server? Skip the runtime installation and [configure the endpoint](https://github.com/Artithera/Agenthera/wiki/Models-and-Inference#external-server).

## Your first task

1. For local inference, put a GGUF file in `models/`. In **Settings → Models**, choose **Local · llama.cpp**, select **Scan library** and choose the model. Adjust hardware and context in **Inference** before selecting **Load model** in **Models**.
2. In **Settings → Workspace**, choose a project folder you trust. Save your settings.
3. Ask the agent to inspect the project before making changes.

> Find the application entry point. Explain what runs at startup, cite the files you read, and leave the source unchanged.

The normal tool schema and system prompt remain stable throughout a turn to maximize prompt cache reuse. Source reads use compact line numbers and exact file revisions by default; optional line hashes are available via `anchors: true`. The run log reports input, cached input, evaluated and generated tokens, prefill time, first output latency, decode time and total request duration where the server supplies them. Existing files use one revision bound exact source replacement per call (`old_text`, `text`, and optional `start` to disambiguate duplicate blocks). The runtime finds the exact complete source lines and rejects ambiguous or mismatched blocks before writing. Initial reads fill the byte budget; a start line without an end reads at most 48 lines. Atomic patches report unchanged prefix and suffix ranges and line shifts. Retained source can be reused across verified revisions, and ordinary reads return only uncovered ranges when possible. Explicit whole-file reads retain their all-or-error behavior. Earlier activity previews and internal single patch formats remain supported.

Expand a `read_file` card to compare the answer with the source. If the model only describes what it would do, check [tool calling support](https://github.com/Artithera/Agenthera/wiki/Troubleshooting#the-model-describes-a-tool-without-running-it).

> [!IMPORTANT]
> File tools are workspace scoped and approved automatically by default. Windows commands run natively after independent review; they are not OS isolated. Linux commands use Bubblewrap and the same reviewer. For manual file review, disable **Automatically approve workspace tools** in **Settings → Agent**.

For file size and binary headers, use `read_file` with `binary: true`. For inline Bash commands, set `program` to `bash` and pass the script as one string after `-c`, as in `["-c", "pwd"]`. Agenthera rejects numeric flags, repeated shell names and common cases of a missing `-c` before asking for command approval. A script file can still take arguments, as in `["build all.sh", "--check"]`.

Use `7z l` for archives and `list_files` for extracted directories. Agenthera catches ISO archive arguments sent directly to PowerShell before command review. After extraction it reports the verified workspace directory when available. On PS2 discs it also checks the boot manifest and executable header. If a command hits the capture limit, a search with no matches cannot rule out entries in the omitted output.

On Windows, all `run_command` calls use the real installed tools and network, including PowerShell, Bash, package managers and compilers. Windows Sandbox is not used. The model no longer selects a backend; legacy requests are mapped to native execution and still require review. The command working directory and structured file operations are validated within the selected workspace. Native processes are not filesystem isolated and may access external resources; never approve untrusted commands. Disable native commands in **Settings → Agent → Command execution** to use file tools only. Linux retains its offline Bubblewrap command sandbox. Direct argument arrays use literal spaces, and Bash pipelines use pipefail. On Windows native commands append Git's core.longpaths=true to the child environment when possible, including Git invoked by build tools; no global Git or Windows registry changes are made. This does not remove every Windows path limitation. CLI reviewers use non-thinking JSON output on managed models; command previews retain early actionable errors. Large command results use a context-sized head/tail preview preserving both output streams, with an output ID for `read_command_output` (literal search or line pagination). The last eight oversized logs are retained for the current turn; native and Linux capture is limited to 512 KiB per stream. The activity card displays a bounded preview. No command is rerun to retrieve cached output. Use `discover_tools` to resolve available executables without launching them. On Windows, `environment_info` inventories installed tools and managers, and `discover_releases` lists public GitHub release assets and published digest metadata. Downloads, integrity checks, extraction and installation use ordinary approved native commands; there is no specialized installer. Native commands receive `AGENTHERA_TOOL_CACHE` pointing to a persistent user-local directory. The agent can create directories and install tools there using its chosen commands; `register_tool_path` adds an existing directory inside the cache to future native command PATH with explicit approval, without changing global PATH. Previously cached receipt-based tools remain discoverable. Windows `search_repositories` queries public GitHub through a fixed HTTPS endpoint and the system curl executable after explicit approval; it does not install or run repository code. Direct Git repository operations require a repository within the workspace ancestry, and approved host commands set Git's discovery ceiling to prevent accidental parent repository discovery. Direct Git clones also validate destination paths relative to their selected cwd, add an explicit destination when omitted, reject parent traversal, redirected paths and alternate Git directory options, and direct ordinary shell-based clone requests to the structured command. Git Bash is launched with CHERE_INVOKING=1 to retain its starting directory. This is not isolation of arbitrary host commands. Missing file lookups are rechecked before repeating them. `read_file` recognizes ELF headers by magic bytes (including extensionless or numeric disc executables); `binary: true` and optional byte `offset` expose a bounded hex window. Existing PS2 boot manifests are resolved against the extracted directory and the original ELF header is verified at startup and on manifest reads/listings. Full ISO extraction requests are blocked when existing boot files are found unless `allow_reextract: true` is explicitly supplied; this does not prove all assets or disc identity. ELF section extraction must be intentional (`purpose: "change"`). A zero-file extraction is not a successful artifact check. Repeated identical CLI syntax failures are not executed again within the same turn. For ISO extraction, use `7z x archive.iso -oextracted`.

**CLI Auto Review** checks each `run_command` request using the exact arguments, resolved executable, working directory, objective and execution plan. The review card sits directly below its command and expands independently. A denial blocks execution. An Ask verdict, invalid response or unavailable reviewer requires confirmation.

By default, local rules must also allow automatic approval. To follow every valid Accept verdict, enable **Settings → Agent → Tool approval → Automatically run every command the reviewer accepts**. This makes local risk findings advisory, including for shell scripts and commands that access files outside the workspace. Windows commands run with your user permissions. Turning the option off restores your previous command rules. File approvals and separate web request prompts are unaffected.

**Web browsing:** `web_search` uses DuckDuckGo's HTML search interface without a paid API; `web_open` reads public HTTPS static HTML/text and returns source URLs and a page ID; `web_find` searches or pages through up to eight retained pages in the current turn without another network request. Requests require explicit approval, use system curl with no cookies or proxy, pin a public IPv4 address, restrict redirects and response sizes, and never execute page scripts. Disable browsing in **Settings → Agent → Web browsing**. Search providers may rate limit or change markup; JavaScript-only sites, PDFs, authenticated pages and IPv6-only hosts are not supported. The local model should cite retrieved URLs; this is not OpenAI's hosted search index.

Browser previews run outside the command sandbox. Choose **Approve once** for a single preview or **Always allow screenshots** for all HTML previews in the displayed workspace, including future chats. Only trust workspaces whose scripts you trust. Vision settings still control whether images go to the model. To remove a grant, open **Settings → Agent → Screenshot permissions**, select **Revoke** and save settings.

## Conversation history

Right-click a conversation and select **Delete conversation**. The confirmation appears beside the selected conversation. By default, deletion hides the conversation from the sidebar but retains its saved messages for the current workspace's `chat_history` tool, including after restarting. Check **Also remove from workspace chat history** to permanently remove its stored snapshot.

## Team mode

Select **Team** beside the model picker before sending a message. **Strategist** speaks first, chooses a plan and may ask a specialist a consequential question. **Practicality** checks feasibility and **Critic** reviews risks and missing checks. Only Strategist may initiate a peer reply; the named advisor speaks next. A substantive directed answer replaces that advisor's redundant opening contribution. Advisors use direct, streamed responses without a separate reasoning phase; the lead's reasoning setting is unchanged. Each member replies in a separate chat message with their name and avatar. Mentions such as `@Critic` appear in blue. Agenthera combines the advice into one response and handles all tools under your existing approval settings.

Team replies stream directly into chat, including directory paths and code snippets. Specialists independently choose their approach and can inspect workspace files, search source, and research public documentation when web browsing is enabled. Existing workspace validation and web approvals still apply. Advisors cannot access sensitive files, chat history, write files, or execute commands; Agenthera retains responsibility for modifications. Each advisor defaults to three investigation calls per contribution (configurable 0–6), with a shared 18-call limit per user turn. Zero disables advisor tools. Identical investigation calls within a contribution are not repeated.

Use **Settings → Agent → Agent team** to limit advisor tokens independently. Zero uses an automatic 256-token advisor limit, independent of the lead's limit. Explicit advisor limits are capped at 2048 tokens; the smaller lead limit and remaining context still apply. Repeated decoding sequences are stopped during streaming, discarded, and retried once with a shorter budget and more conservative sampling. If the retry fails, the team continues without that contribution. If a member reaches a token limit after producing text, Agenthera marks the reply as partial and shares the available advice. A partial reply cannot trigger a peer turn.

Open **Settings → Agent → Team system prompts** and expand a member’s name to edit their prompt. **Reset to default** restores that member’s instructions. A blank prompt also uses the default. Shared project instructions still apply. Select **Save settings** to keep edits after restarting.

Team mode is off by default. The toggle applies to future chat messages across conversations. To keep it after restarting, use **Settings → Agent → Use team mode for chat** and select **Save settings**.

Choose how each turn starts in **Settings → Agent → Agent team**.

* **Full team** starts with three requests. Managed models process them in sequence. External servers receive the first two in parallel. Critic sees both proposals before responding.
* **Critic only** starts with a single independent review of the request.
* **On demand** skips opening requests and automatic failure reviews. The lead can still ask for help.

Successful tools never trigger automatic advice. By default Critic reviews up to two batches with new failures per turn. Denials, repeated failures and routine patch recovery do not trigger a fresh review. Command approval remains independent.

Agenthera can use `consult_team` for up to six fresh consultations per turn. Identical questions reuse the previous answer while the evidence is unchanged. Full team openings and direct consultations allow one peer reply by default. Set the limit from zero to three. Each contribution costs a model request. Strategist may use a directed question such as `@Critic: Which edge case is missing?` only when specialist input could materially improve the result. Other advisors cannot schedule peer replies. Any advisor can interject Agenthera during Full team execution: one rotating specialist reviews meaningful new tool evidence at a safe checkpoint and returns PASS unless a material correction is needed. The interjection budget defaults to three checkpoint reviews per turn (zero disables successful checkpoint reviews); failure reviews have their own limit. Critic only retains failure reviews; On demand never runs automatic reviews. External models must support disabling thinking for the no-thinking request to affect inference. A **No objections** result (PASS) is neutral and does not enter the lead's context. Automatic checks that pass remain silent in chat; explicit openings and consultations retain their neutral result. Strategist actively delegates useful specialist investigations and gets one retry if its opening is empty. Semantic Engine tasks stay independent.

## Customize Agenthera

Use **Find settings** to locate a section by topic, such as GPU, approval or font size. **Appearance** previews chat text size, width, spacing and profile pictures. You can also turn off automatic scrolling or choose **Ctrl + Enter** to send. Select **Save settings** to keep changes after restart.

Under **Appearance → Token streaming**, choose **Standard**, **Sequential** (alternative tokens crossfade upward into the sampled token), or **Convergence** (alternative tokens dissolve together). The optional styles use real server token probability metadata for plain assistant prose. With the local llama.cpp runtime, Sequential and Convergence use a non-streaming Chat Completions response because llama.cpp omits probability metadata from streamed Chat Completions chunks; Agenthera then replays the alternatives at 30 tokens per second with 650 ms transitions. Standard retains live streaming. Tool calls remain enabled. Markdown structures, team advisors, reasoning and tools retain standard rendering. Missing or unusable probabilities, including on some speculative decoding runtimes, fall back to standard streaming. Only sampled text is stored or passed back to the model.

In **Inference**, the Focused, Balanced and Creative presets change only temperature and Top P. **Runtime logs** lets you filter and copy matching entries. Check copied logs for private details before sharing.

### Automatic inference

Open **Settings → Inference**, unload any active model, and enable **Auto**. Select **Load with Auto** to see the chosen values, or send a message to load the selected model. **Save settings** remembers the mode. Turning Auto off restores the manual settings. Agent permissions, team settings and the Reasoning toggle stay under your control.

On each local load, Auto checks the GGUF metadata, model size, available processor threads and free GPU memory reported by the selected llama.cpp runtime. It chooses context, batch sizes, threads, cache settings, projector placement and compatible MTP options. The runtime fits GPU layers and MoE experts with a memory reserve. The context target ranges from 8K to 32K tokens, capped by the model's advertised context. If GPU information is unavailable, Auto uses the smaller target. These are starting estimates. Auto does not benchmark every configuration.

Auto uses valid sampling recommendations embedded in the GGUF and fills gaps with Agenthera defaults. It uses a fresh seed for each request and caps output at a quarter of the context, up to 8192 tokens. With an external server, Auto only adjusts supported sampling values and the output limit using the context capacity you enter in **Models**.

### Running a mixture of experts model

Unload the managed model before changing hardware options. For [Ornith 1.5 35B IQ3_XXS](https://huggingface.co/lavendercomputing/Ornith-1.5-35B-A3B-Heretic-MTP-APEX-GSQ-RCO-GGUF), select the GGUF in **Models**, then open **Inference → Mixture of experts (MoE)** and select **Apply Ornith 35B · 8 GiB preset**. Save settings and load the model. This text preset clears the projector selection and turns off automatic projector discovery. It keeps the selected model, CPU thread count and sampling preferences. To use vision, select the matching projector separately.

The preset requests 99 GPU layers, keeps expert weights for the first 28 layers on CPU, uses 8192 context tokens, a batch of 256, a microbatch of 128 and F16 caches. Native MTP requests three draft tokens when supported by the model metadata. These settings apply to subsequent model loads until changed. Expert controls are skipped for dense models.

* If VRAM is tight, increase the number of CPU expert layers or select **All on CPU**. This still lets attention run on the GPU. Lowering the microbatch can reduce temporary memory during prompt processing.
* Automatic fitting lets llama.cpp choose the GPU layer count with a configurable memory reserve. Your explicit context size still applies.
* The optional GPU expert cache uses additional VRAM for CPU resident experts. Start at zero. With a cache enabled, the CPU percentage controls how often the CPU handles cache misses after the cache fills. Older servers may lack these options.

## Documentation

| I want to… | Guide |
| --- | --- |
| Install the runtime or update a build | [Installation](https://github.com/Artithera/Agenthera/wiki/Installation) |
| Fit a model in memory or adjust generation | [Models and inference](https://github.com/Artithera/Agenthera/wiki/Models-and-Inference) |
| Understand edits, tool output and browser checks | [Agent workflow](https://github.com/Artithera/Agenthera/wiki/Agent-Workflow) · [Tool reference](https://github.com/Artithera/Agenthera/wiki/Tool-Reference) |
| Control what the agent can access | [Approvals and privacy](https://github.com/Artithera/Agenthera/wiki/Approvals-and-Privacy) · [Command isolation](https://github.com/Artithera/Agenthera/wiki/Command-Isolation) |
| Keep project conventions across chats | [Memory and history](https://github.com/Artithera/Agenthera/wiki/Memory-and-History) |
| Review files on a schedule or after changes | [Semantic Engine](https://github.com/Artithera/Agenthera/wiki/Semantic-Engine) · [Rule configuration](https://github.com/Artithera/Agenthera/wiki/Rule-Configuration) |
| Diagnose a failure or change the code | [Troubleshooting](https://github.com/Artithera/Agenthera/wiki/Troubleshooting) · [Development](https://github.com/Artithera/Agenthera/wiki/Development) |

## Contributing and licensing

Read the [collaboration guide](COLLABORATION.md) before opening a pull request. Report vulnerabilities privately through the [security policy](SECURITY.md).

Copyright © 2026 Artithera and Agenthera contributors. Licensed under [AGPL v3 only](LICENSE) with [additional terms under Section 7](LICENSE-TERMS.md). Preserve the [attribution notice](NOTICE.md) and follow the [branding policy](BRANDING.md). [Bundled fonts](assets/fonts/README.md), llama.cpp and model weights have separate licenses.
