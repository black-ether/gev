#!/usr/bin/env bash
# Sample shell fixture for rrg tier-1 tests.

# Create a parser over a string.
new_parser() {
  local src="$1"
  echo "$src"
}

# Return the next token, or empty at end of input.
next_token() {
  local src="$1"
  local pos="$2"
  if [ "$pos" -ge "${#src}" ]; then
    return 1
  fi
  echo "$src" | cut -c "$((pos + 1))"
}

# Double a number.
double() {
  echo $(( $1 * 2 ))
}
