# Security Policy

## Supported versions

Agenthera is in active development. Security fixes are directed to the current main branch and the latest maintained release, when one is available. Older development builds are not guaranteed to receive fixes.

Before reporting a vulnerability, reproduce it against the latest revision when practical.

## Reporting a vulnerability

Please report suspected vulnerabilities privately through [GitHub Security](https://github.com/Artithera/Agenthera/security).

If private vulnerability reporting is available, select **Report a vulnerability**. If it is unavailable, contact a repository maintainer privately. If no private contact method is listed, open a minimal public issue requesting a private reporting channel without disclosing vulnerability details.

Do not publish exploit code, credentials, private workspace data or detailed reproduction instructions in public issues before coordinating disclosure.

A useful report includes:

- A description of the vulnerability and its potential impact.
- The affected version or commit, operating system and inference provider.
- Relevant configuration, including whether Auto Review was enabled.
- Minimal reproduction steps in an isolated test workspace.
- Sanitized logs or proof of concept, with secrets and personal information removed.
- Suggested mitigation, if known.

Maintainers should assess the report, coordinate remediation and agree on an appropriate disclosure timeline with the reporter. No guaranteed response or remediation time is established at this stage.

## Security model

Agenthera's GUI, model runtime and direct file tools operate with the permissions of the account running it. CLI command execution requires an operating system sandbox: Windows Sandbox or Linux Bubblewrap. No unrestricted host fallback is provided.

The interactive HTML preview requires separate approval for each capture. It starts a system browser with a temporary profile outside the command sandbox. Only approve trusted pages and assets. Browser script execution and network access do not have the isolation guarantees of sandboxed commands. The page can load supported local web assets through a temporary loopback server. Screenshots can include private information and are shared with the configured model when vision input is enabled.

Managed llama.cpp binds to the loopback interface, uses a generated API key and is controlled by the runtime manager. External inference endpoints must be trusted: conversation content, tool results and review requests are transmitted to the configured endpoint. The current HTTP transport does not provide HTTPS.

Workspace file tools validate paths and apply approval policies. CLI commands can execute arbitrary code, including project scripts, build hooks and dependencies, only inside the selected OS sandbox. Networking is disabled; writable workspace changes persist and may influence future host builds. The preflight rejects links, special files and nested Linux mounts, but path checks do not eliminate concurrent host filesystem races. Windows guest output is untrusted; a failed VM shutdown or abrupt host exit may require manual session cleanup.

Auto Review uses an independent LLM review subagent and a deterministic local policy. When workspace auto approval is disabled, automatic CLI approval requires both to permit the action. Unknown, high and critical local findings require confirmation in that mode, as do Windows guest commands whose identity is not attested from the host. Workspace auto approval is enabled by default for validated file operations and OS isolated commands; it intentionally trusts commands with the selected project and may allow destructive project changes. Recognized sensitive direct file operations and semantic proposal commits still require approval. Commands may access any files exposed inside their workspace mount, so do not treat the sandbox as secret isolation within a project. Invalid verdicts, uncertainty and policy disagreements require manual approval. Model output and review results are not proof of safety.

## Security sensitive areas

Reports are particularly useful in these areas:

- Workspace path traversal, symlink or junction escapes and unsafe file writes.
- Command injection, executable substitution and approval bypass.
- Prompt injection that results in unauthorized tool execution or data disclosure.
- Reviewer verdict manipulation or malformed streamed tool calls.
- Runtime authentication, unintended network exposure and credential handling.
- Unsafe archive extraction, runtime download integrity and dependency vulnerabilities.
- Process cancellation, resource exhaustion and unintended persistence.

A concerning model response alone is not necessarily a vulnerability. Describe the actual security boundary crossed or unauthorized action enabled.

## Recommended precautions

- Use trusted models, runtime binaries, inference endpoints and workspaces.
- Keep Auto Review disabled when evaluating unfamiliar or untrusted projects.
- Review command arguments and side effects before approving execution.
- Run the application with ordinary user privileges, not administrator privileges.
- Avoid placing secrets or sensitive files in workspaces accessible to the agent.
- Keep Rust dependencies, runtime binaries and graphics drivers updated.
- Use operating system isolation where stronger containment is required.

## Coordinated disclosure

Test only systems and data you own or are authorized to access. Avoid unnecessary access, destructive testing and disclosure of third party information. Share the minimum evidence necessary to reproduce the issue.

Security reports should be handled separately from routine bug reports and feature requests. See [COLLABORATION.md](COLLABORATION.md) for ordinary development contributions.
