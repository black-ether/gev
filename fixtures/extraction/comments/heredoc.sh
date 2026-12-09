#!/bin/sh
cat <<'EOF'
# Not a comment inside the heredoc
echo hello
EOF

# Real section
run_it
