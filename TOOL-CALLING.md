# Tool calling and execution

Agenthera uses an application-owned tool loop compatible with OpenAI Chat Completions. The runtime owns validation, execution policy, cancellation, event reporting, result correlation, and continuation. Models propose calls; they do not execute them.

## Execution contract

1. Advertise the tools available for this request and their JSON argument schemas.
2. Decode complete calls only. Reject malformed JSON, duplicate IDs, unknown tools, and non-object arguments before dispatch.
3. Validate each argument against the registered schema: required fields, supported keys, JSON types, enums, numeric bounds, string lengths, and array limits.
4. Preserve the model's tool-call ID and return one result for every accepted call.
5. Continue the model loop with the original assistant tool-call message and the corresponding tool results.
6. Enforce the per-turn call budget, task deadline, cancellation state, and configured round limit.

Tool schemas use `additionalProperties: false`. Runtime validation remains authoritative; provider-side strict structured output is not assumed because Agenthera must also work with local and OpenAI-compatible inference servers that implement different subsets of strict schema features.

## Execution policy

The scheduler classifies operations by their side effects rather than assuming all calls in one response are safe to parallelize.

- Independent local operations (calculator, local time, environment and installed-tool discovery) may share a bounded parallel wave.
- Public web requests and repository or release discovery are approval-gated barriers. Web GET requests retry transient transport or HTTP failures up to twice within the already approved request, so retries do not trigger duplicate approval prompts.
- Workspace reads may run together and may share a wave with independent stateless reads.
- Reads whose canonical targets are inside the workspace root's `.agenthera/` directory are automatically allowed. The exception applies only to reads and does not cover redirected paths, writes, or commands.
- Filesystem conflicts are calculated from resolved paths. A read conflicts with a write to the same path or an ancestor/descendant path.
- Writes, shell commands, approvals, stateful page lookups, screenshots, and desktop control are ordering barriers.
- Results are returned in original tool-call order even when workers finish out of order.

The maximum parallel wave is the existing user-configured limit, clamped to 1–8 workers.

## Failure and retry policy

Failures are categorized as invalid arguments, missing resources, permissions, conflicts, timeouts, transient remote failures, cancellation, or execution failures. Tool messages preserve the actionable diagnostic and add a consistent category and recovery instruction.

Automatic retries are limited to transient failures of idempotent public web GET requests. They use at most two retries with a short bounded delay after approval and check cancellation while waiting. The approval is not repeated for each retry. File writes, commands, approvals, repository discovery, release discovery, and desktop actions are never automatically retried.

Computer Use calls are sequential. Exact duplicate calls in one response are suppressed before the second action can run. A failed-action cache is invalidated only by a new monitor enumeration or a fresh image from the same monitor, not by unrelated successful actions on another display.

## Live edit strategies and previews

Existing-file changes use the streamed `live_edit` transaction. Its default `auto` strategy is incremental and line-addressed. This keeps localized edits bounded to an original source window instead of asking the model to regenerate an entire file.

- Use `auto` or `incremental` for localized edits and ordinary maintenance.
- `full` is an explicit opt-in reserved for instructions that explicitly ask to rewrite the entire file or document, no larger than 2,400 bytes. It cannot be combined with `start_line` or `end_line`; an instruction to add or modify a feature must use `auto` or `incremental`.
- The center editor applies revision-ordered preview changes. Full-document previews are reconciled against the final completed response before validation and commit.
- When a model continuation replays a short complete line, de-duplicate that line at the stream boundary. Matching punctuation or fragments inside a line must not be removed.
- Duplicate-block validation rejects a repeated declaration-bearing block only when it actually occurs more often in the candidate than in the original. A newly added declaration appearing once is valid.
- A failed or cancelled live edit restores the on-disk source; only a validated candidate is committed.

## Website screenshot verification

Website edits are verified with the built-in browser screenshot tool. The screenshot can be captured even when a visible-text assertion fails; that image is retained for inspection, but the failed assertion remains unresolved.

- `expect_text` checks normalized visible text across the whole document, including content below the viewport.
- Each independent expected phrase must be separated by a literal newline. A single-line value is one contiguous phrase, not a list of words. For example, use `Goby\nAbout Me\nProjects` to check three labels independently.
- When an assertion fails, inspect the attached screenshot and missing-phrase diagnostic before editing source. Correct malformed expectations when the image already shows the content; change the page only when the image supports that diagnosis.
- A later command test or screenshot without `expect_text` does not clear a failed text assertion. Capture again with a passing assertion before reporting complete verification.

## Budgets

A turn is bounded by:
- 128 tool calls total, counting every returned call/result.
- 30 minutes wall-clock task duration, enforced by a cancellation watchdog.
- The existing configured maximum model rounds.
- Existing per-request, per-command, and cancellation limits.

The call and deadline checks run before another model request and before a batch is dispatched. A batch that would exceed the remaining budget is rejected without partial dispatch.

## Benchmark

Two opt-in microbenchmarks cover both stages of the local tool contract:

```sh
cargo test --release --bin agenthera benchmark_tool_call_validation_throughput -- --ignored --nocapture
cargo test --release --bin agenthera benchmark_tool_schema_validation_throughput -- --ignored --nocapture
```

The decoder benchmark validates 16-call batches and reports calls per second. The schema benchmark exercises eight real tool schemas and reports validations per second and nanoseconds per validation. These measure local decoding and argument validation, not model inference or end-to-end task success. CI executes both in the Linux job after the strict checks. Functional regression coverage separately exercises malformed schemas, nested objects, duplicate IDs and desktop calls, scheduler barriers, error classification, bounded retries, and task deadlines.

## Compared implementations

- [OpenAI function calling](https://developers.openai.com/api/docs/guides/function-calling): schema-driven calls, explicit `parallel_tool_calls`, and whole-task call/deadline budgets. Agenthera adopts the explicit policy and bounded budget, while enforcing schemas locally for server compatibility.
- [Anthropic client tool loop](https://platform.claude.com/docs/en/agents-and-tools/tool-use/how-tool-use-works): execute model-proposed client tools, return results tied to the tool-use blocks, and continue until the model finishes. Agenthera retains the call-ID/result round trip.
- [LangGraph ToolNode](https://reference.langchain.com/python/langgraph.prebuilt/tool_node/ToolNode): bounded parallel tool execution and configurable error handling. Agenthera applies a Rust-native policy scheduler and explicit recovery categories.
- [OpenHands Agent SDK](https://github.com/OpenHands/docs/blob/main/sdk/arch/agent.mdx): action/observation events, per-action outcomes, interruptible execution, and confirmation before high-risk actions. Agenthera keeps its current event model, Computer Use approval, and workspace review gates.

These are behavioral comparisons, not dependencies. Agenthera keeps its native Rust runtime and provider-agnostic transport.
