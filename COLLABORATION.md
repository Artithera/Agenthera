# Collaboration

Agenthera is a native Rust workspace for local agentic software engineering. Contributions that improve reliability, usability, performance, security and model compatibility are welcome.

## Areas of interest

- Native desktop interface and accessibility.
- Local inference, model lifecycle and hardware efficiency.
- Agent orchestration, context management and tool execution.
- Streaming, reasoning presentation and subagent activities.
- CLI review, approval controls and workspace security.
- Windows and Linux compatibility.
- Regression testing, documentation and reproducible bug reports.

## Getting started

Fork the repository, clone your fork and create a focused branch from main.

~~~bash
git clone https://github.com/Artithera/Agenthera.git
cd Agenthera
git switch -c feature/your-change
rustup update stable
cargo build --release
~~~

If using a fork, replace origin with your fork's Git URL before pushing. See the [README](README.md#getting-started) for runtime setup and native build requirements.

For substantial changes to architecture, permissions, dependencies or the user interface, open a discussion issue before implementing the proposal. Explain the problem, intended behavior, tradeoffs and verification plan.

## Engineering principles

- Prefer native Rust implementations and minimal dependencies.
- Preserve existing behavior unless a change is intentional and documented.
- Keep rendering, inference, runtime management, tools and review logic separated.
- Avoid blocking the interface thread with inference or command execution.
- Use bounded resources and appropriate cancellation and error handling.
- Investigate root causes rather than concealing errors.
- Treat model output, file contents and command results as untrusted input.
- Preserve explicit user approval boundaries and fail safely when behavior is uncertain.
- Prefer straightforward, maintainable code over unnecessary abstractions.

## Verification

Run the relevant regression tests and compilation checks:

~~~bash
cargo test
cargo check
~~~

Use Rust formatting and Clippy to inspect new code where practical:

~~~bash
cargo fmt --all -- --check
cargo clippy --all-targets
~~~

Avoid unrelated formatting changes across the repository. Add focused tests for new behavior and regression fixes. For interface changes, verify the actual rendered result. For inference changes, test with a compatible model when available and document the runtime and model used.

The existing CI workflow runs tests and compilation checks on Windows and Linux. Do not represent a successful compilation check as proof of working live inference or visual correctness.

## Pull requests

Keep each pull request focused on one coherent change. Include:

- The problem being solved and the intended result.
- A concise description of the implementation and affected modules.
- Tests executed and their actual results.
- Known limitations, unverified behavior and relevant compatibility implications.
- Screenshots for visual changes when useful.

Explain any new dependency, permission, network request or significant resource cost. Do not include model weights, runtime binaries, local settings, credentials, private logs or build artifacts.

Wait for review and applicable checks before merging. Passing checks are necessary evidence, not a substitute for review of correctness and security.

## Bug reports and feature requests

For bugs, include the commit or version, operating system, reproduction steps, expected behavior, actual behavior and sanitized diagnostic output. Include model and runtime details when inference is involved.

For features, describe the objective, intended workflow and why the existing behavior is insufficient. Prefer a focused implementation proposal over a broad list of unrelated features.

Report vulnerabilities privately according to [SECURITY.md](SECURITY.md), not through public bug reports.

## Communication

Be technically precise, constructive and direct. Critique implementations and ideas rather than contributors. Distinguish verified results from assumptions, and disclose limitations instead of hiding them.

AI assisted contributions are welcome, but contributors remain responsible for understanding, reviewing, testing and having the rights to submit their changes.

## Licensing

Agenthera is licensed under the GNU Affero General Public License, version 3 only (AGPL-3.0-only), with the [Section 7 additional terms](LICENSE-TERMS.md). By submitting a contribution for inclusion, you agree to license that contribution under the same terms, and confirm that you have the right to do so. Preserve the [copyright and origin attribution](NOTICE.md) and identify independent derivatives consistently with the [branding policy](BRANDING.md).

Do not incorporate code or assets with incompatible or unclear redistribution terms. Preserve applicable copyright and license notices for third party components. Model weights and external runtime binaries have separate licensing requirements.

See [LICENSE](LICENSE) for the complete license.
