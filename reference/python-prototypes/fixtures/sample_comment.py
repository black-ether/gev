#!/usr/bin/env python3
# Sample file for comment_scan.
# It shows the rules: standalone comments start sections,
# trailing comments do not, and titles are one sentence.

import os

# Load the configuration. This loads settings from disk,
# and falls back to defaults when the file is missing.
config = load_config()

value = 42  # trailing comment, not a section

# -----
# A separator line above does not start a section.
# The next real comment does.

# Start the server and serve requests.
start_server(config)

# ----------

# A very long single comment line that goes on and on and on and on and on and on and on and on and on. It has a second sentence that should be cut off.
print("done")
