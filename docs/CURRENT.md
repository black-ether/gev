# Current development checkpoint

**Branch** · `development/a8j-macos`, based on A8j.3c (`f6f7867`). The active specification is [A8J.md](extensions/A8J.md). Hana owns A8j.3d on `development/a8j`.

## A8j.4a decisions

The [Darwin API probe](https://github.com/black-ether/rrg/actions/runs/48266575867) passed on macOS 15 Apple Silicon and Intel. On both runners, `renameatx_np(RENAME_EXCL)` preserved an occupied destination, including a case-folded collision. Descriptor-relative `openat` rejected linked directories, and a nonblocking open let file-type validation reject a FIFO. Copied thin and universal executables ran, the child lacked the close-on-exec lock descriptor, signal termination was observable, and unlinking a running executable did not stop the child. Absolute `posix_spawn` rejected a malformed Mach-O and a dylib with ENOEXEC. It deliberately accepts a valid shebang, so Mac launch requires a native-file precheck.

## Next action

A8j.4b will share Linux's Unix source, lock and launch code with macOS, use Darwin's exclusive rename for publication, and recognize thin and universal 64-bit Mach-O with a matching target slice and bounded executable headers. Keep Darwin responsible for final loader validation. Source and registry paths retain link rejection. Use real fixture paths under `/private/var` on macOS because the runner's `/var` is a symlink. The follow-up probe checks descriptor-based quarantine preservation before using it in staging.
