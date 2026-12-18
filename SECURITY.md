# Security Policy

## Supported versions

Agenthera is in active development. Security fixes are directed to the current `main` branch and the latest maintained release, when one is available. Older development builds are not guaranteed to receive fixes.

Before reporting a vulnerability, reproduce it against the latest revision when practical.

## Reporting a vulnerability

Please report suspected vulnerabilities privately through [GitHub Security](https://github.com/Artithera/Agenthera/security).

If private vulnerability reporting is available, select **Report a vulnerability**. If it is unavailable, contact a repository maintainer privately. If no private contact method is listed, open a minimal public issue requesting a private reporting channel without disclosing vulnerability details.

Do not publish exploit code, credentials, private workspace data, or detailed reproduction instructions in public issues before coordinating disclosure.

A useful report includes:

- A description of the vulnerability and its potential impact.
- The affected version or commit, operating system, and inference provider.
- Relevant configuration, including whether CLI Auto Review and automatic approval were enabled.
- Minimal reproduction steps in an isolated test workspace.
- Sanitized logs or proof of concept, with secrets and personal information removed.
- Suggested mitigation, if known.

Maintainers should assess the report, coordinate remediation, and agree on an appropriate disclosure timeline with the reporter. No guaranteed response or remediation time is established at this stage.

## Security model

Agenthera is a desktop application. Its GUI, model runtime, and direct file tools operate with the permissions of the account running it. Workspace path validation and approval policies reduce unintended access, but they do not make the application a security boundary.

### Command execution

- **Windows:** Commands run natively as the current Windows user. There is no Windows Sandbox or OS level process isolation. Commands may access files outside the selected workspace, credentials, installed tools, and the network. Treat command approval as authorization to run code with your user privileges.
- **Linux:** Commands run through Bubblewrap with an offline sandbox configuration. The available isolation depends on the host kernel and Bubblewrap installation. Do not assume equivalent isolation on unsupported platforms; commands are disabled when no supported backend is available.

CLI Auto Review asks an independent model to assess command intent and risk. By default, both the reviewer and local rules must allow automatic execution. Enabling **Automatically run every command the reviewer accepts** makes local findings advisory. A mistaken or manipulated Accept verdict can therefore authorize a harmful native Windows command. Ask, invalid responses, and failed reviews require confirmation. Deny blocks execution. Auto Review is not a substitute for OS isolation or human review.

File approval settings are independent of command approval. Disabling native commands on Windows leaves file tools available.

### Browser previews

Interactive HTML previews run outside the command sandbox in a system browser with a temporary profile. Screenshot permissions can be granted once or persisted for the displayed workspace. Browser script execution and network access do not have the isolation guarantees of sandboxed commands. Pages can load supported local web assets through a temporary loopback server. Screenshots may contain private information and are shared with the configured model when vision input is enabled. Only approve pages and assets you trust.

### Inference endpoints and data

Managed llama.cpp binds to the loopback interface, uses a generated API key, and is controlled by the runtime manager. External inference endpoints must be trusted: conversation content, retrieved file contents, tool results, and review requests are transmitted to the configured endpoint. The current HTTP transport does not provide HTTPS.

Web browsing retrieves public content and does not execute page scripts. Requests require approval and use system curl with restricted redirects, response sizes, and public IPv4 resolution. Search providers may rate limit or change their markup. Browser previews are a separate capability with a broader browser execution surface.

### Workspace and process behavior

Workspace file tools validate paths and apply approval policies. Structured file operations are workspace scoped, but approved native Windows commands are not filesystem isolated. Commands can execute arbitrary code, including project scripts, build hooks, package manager lifecycle scripts, and dependencies. Linux commands use the configured Bubblewrap sandbox.

Workspace changes persist and may influence future builds. Process cancellation does not guarantee that every descendant process has exited. Do not run untrusted project code merely because an independent reviewer accepted the command.

## Security sensitive areas

Reports are particularly useful in these areas:

- Workspace path traversal, symlink or junction escapes, and unsafe file writes.
- Command injection, executable substitution, and approval bypass.
- Prompt injection that results in unauthorized tool execution or data disclosure.
- Reviewer verdict manipulation or malformed streamed tool calls.
- Runtime authentication, unintended network exposure, and credential handling.
- Unsafe archive extraction, runtime download integrity, and dependency vulnerabilities.
- Process cancellation, resource exhaustion, and unintended persistence.
- Browser preview permission scope, local asset access, and screenshot disclosure.

A concerning model response alone is not necessarily a vulnerability. Describe the actual security boundary crossed or unauthorized action enabled.

## Recommended precautions

- Use trusted models, runtime binaries, inference endpoints, and workspaces.
- Keep automatic acceptance of all reviewer decisions disabled for unfamiliar or untrusted projects.
- Review command arguments and side effects before approving execution.
- Run Agenthera with ordinary user privileges, not administrator privileges.
- Avoid placing secrets or sensitive files in workspaces accessible to the agent.
- Keep Rust dependencies, runtime binaries, and graphics drivers updated.
- On Windows, treat every approved command as code running with your account permissions.
- Use operating system isolation where stronger containment is required.

## Coordinated disclosure

Test only systems and data you own or are authorized to access. Avoid unnecessary access, destructive testing, and disclosure of third party information. Share the minimum evidence necessary to reproduce the issue.

Security reports should be handled separately from routine bug reports and feature requests. See [COLLABORATION.md](COLLABORATION.md) for ordinary development contributions.
