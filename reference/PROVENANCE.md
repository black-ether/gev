# Python prototype provenance

The files under `python-prototypes/` are the reference implementations for
the independent extraction-module migration.

- Supplied by Jojo on 2026-12-03 in `prototype.zip`.
- Extracted without intentional content changes to
  `~/workspace/rrg-prototypes/` and copied into this branch for preservation.
- The six principal scripts are `md_fold.py`, `comment_scan.py`,
  `comment_pct.py`, `flag_scan.py`, `command_scan.py`, and `defs_scan.py`.
- Their fixtures and the two PowerPath reference outputs supplied with them
  are preserved in the same directory.
- Python output is a behavioural reference, not unquestionable ground truth.
  Differences found during the migration are classified in the compatibility
  report rather than silently copied or silently corrected.
