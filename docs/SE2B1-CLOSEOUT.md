# SE2b.1 — Windows Supervision Close-out

**Branch:** `shell-execution`
**Accepted implementation:** `5a28c2df8695579e8cb6ccf0b0ce4be1e42acdb3`
**Consolidated baseline:** `fdc49c7`

## Acceptance

- Hana C2-E1: **Accept**; B1–B5 closed; **SE2b-R1 closed**.
- SE2b.1a–1e are complete on the accepted custody, acquisition, reader and
  supervision foundation. No shell transport, Session/collector integration
  or production host enablement is included.

## Verification

- Test workflow `.github/workflows/test.yml` run `50706142012` at
  `fdc49c7`: **success after retry** (attempt 2). The full matrix passed;
  `unix-dev` was **skipped, not passed**.
- Initial attempt failed at the macOS updater `AlreadyExists` check;
  suspected flake, root cause unverified.
- Packaging workflow `.github/workflows/release.yml` run `50706160369` at
  `fdc49c7`: **success** (`publish` skipped).

## Deferred findings (carried forward)

- `reclaim_abandon` post-attempt `reaped` residual alignment.
- Shutdown terminal-phase deadline snapshot behaviour.
- Unbounded abandon channel.
- Setup identity-loss diagnostic asymmetry.
- Defensive caller-contract violations can create additional charged entries
  beyond configured capacity; they remain visible, attributed and fail-closed.

## Preserved obligations

- **Reverse-inheritance protection:** host-wide protection across all
  launchers remains a mandatory gate before host enablement (spec §1.5).
- **Process-terminal shutdown:** Windows registry shutdown is process-terminal;
  recreation cannot reset admission, and a permanently retained lease costs
  one of 64 charges until process exit.
- **Retained-resource diagnostics:** hosts must surface retained rows through
  `resources()`; acknowledgement, abandonment and report eviction cannot hide
  or reclaim retained ownership, and clean-baseline claims are withheld while
  retained resources exist.
- **Separate system-resource protection:** custody capacity is an
  ownership-accounting limit, not a system-resource consumption limit. Host
  integration must separately address execution concurrency, memory pressure,
  process growth, disk exhaustion and resource-sensitive admission.
- **Structural source decomposition:** decomposing the large exec source
  modules is deferred until after SE2b.3.

## Remaining integration obligations

- SE2b.2: Windows shell resolution, Git Bash and PowerShell 7 transport,
  environment-block construction, encoding and console verification.
- SE2b.3: collector, shared mailbox, Session/watch, dispatch, shutdown and
  abandonment integration.
- Production host enablement remains separately authorised; preserve SE3
  recording and per-host gates, including returned unconfirmed abandonment
  evidence.
