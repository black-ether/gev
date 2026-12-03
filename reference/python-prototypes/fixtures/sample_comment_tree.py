# Module header.
import os

# Load the configuration.
def load_config(path):
    # Read the file.
    with open(path) as f:
        # Parse the contents.
        data = f.read()
    return data

# Run the main loop.
for item in items:
    # Process one item.
    process(item)
