# Agenthera audit

Scope: source review of main at 4d755d7 and its predecessor, focusing on approval enforcement, filesystem operations, streaming, persistence, scheduling and UI resource use. This is a source audit, not a penetration test, dependency vulnerability scan, or performance benchmark.

## Addressed

| Area | Finding | Change |
| --- | --- | --- |
| Security | Unknown installed commands could be automatically approved by model judgment | Unknown commands require manual confirmation; local policy and reviewer must both approve eligible commands |
| Security | Sensitive direct reads were automatic | Recognized sensitive paths require approval before content is sent to inference, including resolved targets |
| Security | Workspace supplied recovery journals could cause writes at startup | Recovery now requires explicit rollback approval |
| Security | Windows ambiguous names and alternate streams were not explicitly rejected | Reject reserved device names, stream syntax and ambiguous filename components |
| Security | Private history and semantic state could inherit permissive Unix file modes | Owner only private snapshots and ignore rules for semantic state |
| Bug | Semantic reads could open a special file instead of regular source | Regular file checks before bounded reads |
| Bug | File scoped semantic rules could scan a directory and expose descendants | Reject mismatched directory scopes |
| Bug | Inherited behavior could exceed advertised context budget | Bound initial context; prioritize the selected rule |
| Bug | A failed journal save could leave an in memory proposal marked Applying | Restore Pending on journal failure |
| Bug | Queued jobs could resume on restart | Mark interrupted jobs and queued jobs for explicit retry |
| Bug | A missing change triggered variable could remain uninitialized | Initialize it on the first armed scan |
| Optimization | Frequent filesystem events triggered repeated scans | Rate limit scans to 750 ms; retain periodic fallback |
| Optimization | Unchanged semantic state was rewritten every startup | Persist recovery only when state actually changes |

## Remaining risks and priorities

- High: Commands execute as the user without operating system isolation. Even approved Git inspection or Rust builds can invoke project code and hooks. Use trusted workspaces; process tree termination is incomplete.
- High: Canonical path checks and atomic replacement reduce traversal and partial writes but do not eliminate time of check/time of use races against a concurrent local process. Windows ACL preservation and handle based containment need dedicated platform testing.
- High: External inference uses HTTP. Do not transmit confidential projects over an untrusted network; TLS and credential storage need a separate design.
- Medium: Long chats and cumulative tool arguments remain in model context; context budgeting and compact summaries would reduce prefill time and context overflow.
- Medium: The interface loads all conversations into RAM and renders the selected transcript each frame; add lazy loading and message virtualization, plus incremental syntax highlighting.
- Medium: Semantic scans are rate limited but may repeat work across overlapping scopes; a shared per-file hash cache and change index would reduce I/O.
- Medium: History snapshots and semantic state are plain JSON. Owner only permissions on Unix are not encryption, and Windows relies on inherited ACLs. Disk quotas and stronger recovery for corrupted individual snapshots are future work.
- Medium: Cancellation of a blocked HTTP read can wait for the inactivity timeout. Descendant command processes may outlive cancellation.
- Verification: No committed Cargo.lock was present at the audit baseline. Resolve and audit the dependency graph with cargo audit and cargo deny, then commit a verified lockfile. No CVE status or benchmark results are asserted. CI is the compilation and regression test verification path.


## Command isolation follow-up

Mandatory Windows Sandbox and Linux Bubblewrap backends now replace direct command spawning. Workspace sharing is configurable read only or writable, network access is disabled, and missing backends fail closed. Preflight refuses redirected paths, hard links, special files and nested Linux mounts. Native runtime verification, OS-level filesystem race mitigation, resource quotas and recovery of orphaned Windows VM sessions remain outstanding. See README for prerequisites and compatibility limits.
