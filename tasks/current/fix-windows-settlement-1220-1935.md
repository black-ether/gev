# SE2b.1b ownership, settlement and accounting

Codex started 2026-12-20 19:35:01 +08:00

- [x] A. Guard Windows job creation and caller setup ownership and isolate fixture teardown
- [x] B. Preserve Windows settlement evidence and count and pace cleanup attempts
- [ ] Final local regression and native probe cycle

Checkpoint A `c51de434e2ff5f34b853de3b53fc5e9ee82e541b` passed 60 Windows tests and six watchdog cases. Dispatch recovered the interrupted job. Both unwind cases retained actual stdio in the caller and preserved the original panic. Nine rejected writers recovered. The previous supervisor finished with the next fixture's count at one. B4, B5, pacing and final verification remain.

Checkpoint B passed 65 Windows tests and nine watchdog cases. Reduced rights left live count unknown or signal known without reclamation. Job loss used one exact kill. Empty observation was residual. Inline plus retry counted two. The first test run exposed missing counter resets and a fixture queue timeout, both corrected. Final cycle and archive remain.
