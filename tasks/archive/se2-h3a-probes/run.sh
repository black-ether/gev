#!/bin/sh
# SE2-H3a probes: build and run on a native Linux filesystem.
#   sh run.sh            # builds ./probe_fd and runs every mode
set -e
cd "$(dirname "$0")"
cc -O2 -Wall -Wextra -o probe_fd probe_fd.c -lpthread
echo "== fwd-base (positive control: no closure) =="
./probe_fd fwd-base
echo "== fwd-close (close_range, handshake preserved) =="
./probe_fd fwd-close
echo "== fwd-high (high fd / lowered soft limit) =="
./probe_fd fwd-high
echo "== rev-race (reverse inheritance) =="
./probe_fd rev-race
echo "== eof (EOF delay from captured write end) =="
./probe_fd eof
