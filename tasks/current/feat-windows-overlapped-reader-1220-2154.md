# SE2b.1c Windows overlapped reader

**Partly done.** Verified consolidated baseline `70135c810ee4c3a6184da8c6283922ba031bc504` locally and on origin, including both required ancestors. Only the untracked packet was present.

Agent Codex. Started 2026-12-20 21:54:54 +08:00.

- [x] A. Create and verify private Windows pipes and stable reader ownership
- [x] B. Implement bounded Windows read, completion, cancellation and recovery
- [ ] Verify regressions, assess packet, archive and push unmerged

## Checkpoint A

Seven focused tests passed under the adapted E1 suspended-host watchdog outside the sandbox. Native logon-only ACL, privilege-reduced token, occupied server, separate registered foreign client (PID verified, busy), inheritance flags and protected close recovery passed. Injected PID mismatch and pre-close panic retained accurate ownership. Initial build ran before the module existed. The sandbox denied token restriction and writer access. Native opens also needed FILE_READ_ATTRIBUTES, now granted without generic write or instance creation. No new crate. Reader lifecycle, bounded work, fault tests, final regressions and push remain.

## Checkpoint B

A is `f300f0b35b991b81e41d6a74f1bf48a87f03f516`. All 27 focused reader tests passed on Windows 11 Home build 26300 under the watchdog. Added explicit phases, bounded nonblocking turns, drain, exact cancellation and discard-only recovery. Native tests distinguish live issuer cancellation from issuer exit. The first exit test expected successful cancellation but observed NOT_FOUND. Verified a signalled event before late cancellation and aborted completion afterward. Native synchronous and pending bytes, child merged output and EOF, restricted SID denial, cap and cap+1 flood and late discard passed. Controlled seams cover withheld results, failed cancellation, zero progress, NO_DATA, observation failures, uncertain issuance and panic boundaries. Final regressions, archive and push remain.

## Ownership transitions decided before implementation

All fallible paths borrow the caller's reader lease. The table describes what stays there even without a successful return.

| Boundary | Before and successful transition | Failure or unwind |
|---|---|---|
| Reader allocation, name, security | Allocate pinned kernel storage and a deposit node before handles. Use system BCrypt randomness for 128 fresh bits (extra Cryptography feature on pinned windows-sys), effective logon SID and an explicit writer ACL. | No native resources on allocation failure. Failed preparation leaves the empty slot. |
| Server creation | Empty lease receives valid first instance immediately. | No client on failure. After publication the lease retains server. |
| Client connection | Lease holds server. Publish immediate synchronous writer directly in same lease. | No reconnect. Server stays owned. |
| Identity, event | Both ends stay in lease during both PID checks. Publish valid manual event directly. Only a verified fully prepared writer may transfer into child stdio. | Fail closed. Explicit in-place disposal of acquired handles retains any residual. |
| Read issuance | Idle lease resets and initializes, marks issuing before FFI, publishes sync, pending or error before hooks. | Unknown remains protected. No second issue, reset or close. |
| Sync, pending and observation | Same allocation through nonblocking reap. Pending waits in slices. Publish completed count/error before hooks, retire bytes before consumer. | Failed observation retains operation. Panic disables delivery, preserves payload and allows borrowed discard cleanup. |
| Cancel and late result | Exact operation stays in lease regardless of cancel result. Only definitive completion releases it. Count late bytes once as discarded. | Budget expiry or unwind retains handles and allocation for later reap. |
| Disposal | Only proven safe resources close explicitly in place. Settlement and close evidence separate. | Interrupted or ambiguous close stays owned without blind retry. |
| Unwind and transfer | Caller holds lease across protected work and moves only by infallible handoff. Prepared emergency deposit preserves actual resources if the outer slot is lost. | No Drop wait, cancellation, close or abandonment. Recover actual residual for explicit settlement. |

## Original prompt

# SE2b.1c — Windows Named Pipes and Overlapped Reader

## Objective

Implement the Windows named-pipe transport and independently testable overlapped-reader foundation specified in the accepted SE2B1 implementation specification.

Preserve accepted SE2b.1b process supervision.

Do not implement combined process/reader supervision, full custody integration or host enablement in this assignment.

## Repository and baseline

- Consolidation branch: `shell-execution`
- Accepted SE2b.1b implementation: `de517d7166d05bcec96ff0065d7e240a307854bb`
- SE2b.1b documentation closeout: `5430240`
- Implementation branch: `feat/se2b1c-windows-overlapped-reader`

Verify the current working tree, consolidation branch and accepted revision ancestry.

Create the implementation branch from the verified consolidated tip.

If consolidation has not occurred, stop and report rather than silently selecting another baseline.

## Prepared context — read first

`C:\Users\ncode\scripts\gev\tasks\SE2B1C-CONTEXT-PACKET.md`

This packet was prepared by Pi specifically to reduce your initial repository exploration.

Use its revision-pinned source map, structural outlines, specification references, native evidence index and test navigation map.

Verify the packet's inspected revision against your baseline.

Read actual source regions before modifying them. Resolve stale references locally if necessary.

Do not independently reconstruct the entire repository architecture or project history when the packet already provides sufficient navigation.

The accepted specification and actual source take precedence over the packet.

## Authoritative references

- `SE2B1-IMPLEMENTATION-SPEC.md`
- `SE2B1-DESIGN-EVALUATION-CODEX.md`
- `SE2B1B-F-E1-EVALUATION-HANA.md`
- `fix-windows-settlement-1220-1935.md`
- `fix-backend-hook-panic-safety-1220-1236.md`

Use the packet's exact references to existing native named-pipe and overlapped-I/O evidence.

Read only the applicable sections of historical records unless additional inspection is necessary to resolve a concrete issue.

Report unavailable references without reconstructing missing artifacts.

## A. Ownership design before implementation

Establish a concise ownership-transition table covering:

- Server pipe creation.
- Client pipe connection.
- Pipe identity verification.
- Event creation.
- Reader allocation.
- Read issuance.
- Synchronous completion.
- Pending completion.
- Completion observation.
- Cancellation.
- Late completion.
- Reader disposal.
- Unwind and residual ownership transfer.

For every potentially unwinding operation, identify the actual owner before the operation and after success, failure or panic.

Apply the ownership lessons from SE2b.1b:

- Establish accountable ownership before potentially unwinding operations.
- Borrow actual owners through fallible operations.
- Do not rely on a successful return value to preserve residual resources.
- Do not move the only owner into a protected operation that can unwind.
- Preserve original panic payloads.
- Keep settlement evidence independent of disposal evidence.

Keep this design concise. Do not reopen accepted architecture without a concrete blocking finding.

## B. Named-pipe transport

Implement the private Windows pipe transport according to the accepted specification.

Requirements:

- Unpredictable, nonsecret pipe names.
- First-instance protection.
- Local-only connections.
- Single-instance inbound byte-mode server.
- Overlapped server read handle.
- Synchronous client writer.
- Appropriate least-privilege security configuration.
- Correct API-specific invalid-handle checks.
- Noninheritable server and event handles.
- Only the intended child-side handles eligible for inheritance.

Create the client only after successful server creation.

Verify both client and server process identities against the current process before accepting the connection.

Handle collision, mismatch and connection failure with bounded recovery and truthful disposal evidence.

Do not connect to an existing foreign server after server creation fails.

Use the previously validated immediate-client connection approach.

Do not introduce redundant ConnectNamedPipe operations unless a concrete requirement makes them necessary. Any such operation must obey the same stable-storage and completion-ownership requirements.

Preserve the accepted restricted handle-list design.

Process-wide reverse-inheritance protection remains a mandatory host-enablement obligation, not part of this private reader implementation.

## C. Stable overlapped-reader ownership

Implement a private reader owner containing the actual resources required for asynchronous reads.

Requirements:

- Stable OVERLAPPED storage.
- Stable fixed-capacity read buffer.
- Owned server pipe and event handles.
- At most one outstanding read operation.
- Explicit operation lifecycle.
- No Rust references conflicting with kernel mutation.
- No allocation movement or reuse while the kernel may access it.
- Ownership established before entering ReadFile.
- Native result recorded before subsequent fallible work or callbacks.

Represent uncertain issuance or completion conservatively.

A pending operation must remain owned even when a subsequent query, callback, cancellation or disposal fails.

Use existing ownership primitives where appropriate.

Do not introduce a general asynchronous runtime or unnecessary dependency.

## D. Read issuance and completion

Implement the accepted read lifecycle.

Distinguish:

- Synchronous successful completion.
- ERROR_IO_PENDING.
- ERROR_IO_INCOMPLETE.
- Successful completion containing bytes.
- Successful zero-byte completion.
- ERROR_BROKEN_PIPE.
- ERROR_NO_DATA.
- ERROR_OPERATION_ABORTED.
- Other native failures.

Use GetOverlappedResult with the accepted nonblocking completion-observation policy.

Do not classify successful zero-byte completion as EOF.

Do not treat ERROR_NO_DATA as clean EOF without the required evidence.

Broken-pipe completion may establish clean EOF only when no previous capture failure or truncation prevents that conclusion.

Consume completed bytes exactly once.

Record operation completion and restore safe ownership state before invoking any potentially panicking consumer.

Do not issue a new read while an earlier operation remains outstanding or uncertain.

Preserve sticky capture-failure evidence.

## E. Cancellation and residual ownership

Implement cancellation through CancelIoEx for the exact outstanding operation.

Cancellation success, ERROR_NOT_FOUND or another cancellation result must not independently establish completion.

Continue completion observation within the accepted bounded policy.

Requirements:

- Late successful completion is handled exactly once.
- Unexpected aborted completion is not clean EOF.
- Cancellation failure preserves the actual operation owner.
- Withheld completion preserves the actual allocation and associated handles.
- No freeing, reusing or closing resources while kernel access remains possible.
- No cross-thread handle-close cancellation assumption.
- No blind retry of ambiguous or interrupted disposal.
- No automatic abandonment.
- No routine mem::forget or unaccounted resource leak as a cleanup strategy.

Keep unresolved reader ownership explicitly accessible to the caller or prepared ownership recipient.

Use a private ownership interface compatible with later combined supervision and custody integration.

Do not implement the complete SE2b.1e retention system.

Document the precise ownership contract that 1d and 1e must satisfy.

## F. Timing and bounded work

Implement reader-local timing and bounded work according to the accepted specification.

Preserve the established policy:

- Approximately 10 ms supervision cadence.
- At most 16 reads of 8 KiB per work turn.
- Bounded drain and cancellation observation.
- Existing absolute deadline semantics.

The full combined process/reader scheduling policy belongs to 1d.

Expose the necessary reader operations and evidence without prematurely implementing the combined supervisor.

Do not claim hard kernel or scheduler timing guarantees.

## G. Native verification

Use the existing Windows fixture and watchdog infrastructure identified in the context packet.

Write focused regressions for the applicable 1c requirements, including:

1. Successful private pipe creation and connection.
2. Correct client/server identity evidence.
3. Collision or foreign-server rejection.
4. Correct inheritance eligibility.
5. Synchronous read completion.
6. Pending read followed by successful completion.
7. Zero-byte success not interpreted as EOF.
8. Broken-pipe EOF.
9. Conservative handling of ERROR_NO_DATA.
10. Cancellation followed by aborted completion.
11. Cancellation racing with successful completion.
12. ERROR_NOT_FOUND followed by completion observation.
13. Cross-thread cancellation.
14. Cancellation failure with retained operation ownership.
15. Completion withheld beyond the observation budget.
16. Stable OVERLAPPED and buffer addresses throughout outstanding operations.
17. Exactly-once byte consumption.
18. Consumer panic after completion.
19. Panic around read issuance and completion observation.
20. No disposal of resources still potentially accessible to the kernel.
21. Repeated disposal and recovery without stale-handle operations.
22. Preservation of sticky capture-failure evidence.

Distinguish real native observations from injected state-machine cases.

If a native outcome cannot be reproduced reliably, use a controlled seam for the state transition and label the evidence accordingly.

Do not fabricate native evidence or weaken assertions merely to obtain passing tests.

Use unique fixture storage, bounded watchdogs and existing test-isolation mechanisms.

## H. Recoverable checkpoints

Checkpoint A:

- Named-pipe creation and identity.
- Stable reader resource ownership.
- Focused native transport and ownership tests.

Checkpoint B:

- Read lifecycle.
- Completion and cancellation.
- Residual ownership.
- Focused fault-injection and native regressions.

Commit each coherent checkpoint after its focused verification.

If interrupted, preserve the completed checkpoint and record exact remaining work.

## I. Final regression verification

After both checkpoints:

- Windows focused suite, three default-parallel runs.
- Windows focused suite, one serial run.
- Neutral custody tests.
- AI library default execution.
- SE1 shell regressions.
- AI all-targets compilation check.
- git diff --check.

Preserve the accepted 1b process-supervision tests.

Run affected Unix regressions on native WSL ext4 only if shared runtime behaviour changes.

Reuse cached dependencies and build artifacts where safe.

Do not dispatch full CI.

## J. Context preparation experiment

Record a concise assessment of the prepared context packet:

- Whether the inspected revision matched.
- Which packet sections were directly useful.
- Incorrect or stale source references.
- Missing critical source regions or requirements.
- Additional repository exploration required.
- Approximate time from task start to first production edit, if observable.

Do not spend implementation time reconstructing token statistics.

Do not claim token savings without measurement.

## Deliverables

Produce an archived task record containing:

- Exact baseline SHA.
- Both checkpoint SHAs.
- Final tested implementation SHA.
- Ownership-transition summary.
- Native and injected verification evidence.
- Regression results.
- Remaining 1d/1e ownership and integration obligations.
- Context-packet assessment.
- Exact archive path.

Preserve reusable native probe sources and concise observations.

Commit and push the implementation branch unmerged.

## Scope restrictions

No combined process/reader supervisor.

No complete custody integration or SE2b-R1 retention-accounting implementation.

No Windows shell transport.

No Session, CLI, editor, daemon or gevh integration.

No host enablement.

No unrelated refactoring.

No new dependency without concrete justification.

No modification of accepted specification without identifying a blocking issue.

Stop after implementing and verifying SE2b.1c.
