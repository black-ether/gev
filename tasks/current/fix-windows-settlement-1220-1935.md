# SE2b.1b ownership, settlement and accounting

Codex started 2026-12-20 19:35:01 +08:00

- [x] A. Guard Windows job creation and caller setup ownership and isolate fixture teardown
- [ ] B. Preserve Windows settlement evidence and count and pace cleanup attempts
- [ ] Final local regression and native probe cycle

Checkpoint A passed 60 Windows tests and six watchdog cases against source blob 96b41873e7785b923a945bd2ad730bd9f4be5841. Dispatch recovered the interrupted job. Both unwind cases retained actual stdio in the caller and preserved the original panic. Nine rejected writers recovered. The previous supervisor finished with the next fixture's count at one. B4, B5, pacing and final verification remain.
