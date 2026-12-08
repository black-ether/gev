#!/usr/bin/env bash
# Build the variants in release (opt-level 2, matching the repo profile)
# and report binary sizes, unstripped and stripped, plus the delta over
# the no-dependency baseline shell.
#
# Note: the repo's .cargo/config.toml sends all build output to the
# shared <repo>/target, so binaries land in ../../target/release.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")"
BIN=../../target/release

(cd baseline && cargo build --release --quiet)
(cd pulldown && cargo build --release --quiet)
mkdir -p sizes
cp "$BIN/md-baseline" sizes/baseline
cp "$BIN/md-pulldown" sizes/pulldown-own

for name in baseline pulldown-own; do
  cp "sizes/$name" "sizes/$name.stripped"
  strip "sizes/$name.stripped"
done

python3 - <<'EOF'
import os
rows = []
for name in ["baseline", "pulldown-own"]:
    raw = os.path.getsize(f"sizes/{name}")
    stripped = os.path.getsize(f"sizes/{name}.stripped")
    rows.append((name, raw, stripped))
base_stripped = rows[0][2]
print(f"{'variant':<14} {'unstripped':>12} {'stripped':>12} {'delta stripped':>15}")
for name, raw, stripped in rows:
    print(f"{name:<14} {raw:>12,} {stripped:>12,} {stripped - base_stripped:>+15,}")
EOF
