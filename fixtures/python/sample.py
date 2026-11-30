#!/usr/bin/env python3
"""Sample Python fixture for rrg tier-3 tests.

Covers imports, module constants, a class with methods, and a free
function with a docstring.
"""

import os
import sys
from collections import defaultdict

VERSION = "1.0.0"
MAX_ITEMS = 100


class Parser:
    """A tiny parser state holder."""

    def __init__(self, src):
        # Source text being parsed.
        self.src = src
        self.pos = 0

    def next_token(self):
        """Return the next token, or None at end of input."""
        if self.pos >= len(self.src):
            return None
        tok = self.src[self.pos]
        self.pos += 1
        return tok


def main():
    """Entry point: parse stdin and print tokens."""
    parser = Parser(sys.stdin.read())
    while True:
        tok = parser.next_token()
        if tok is None:
            break
        print(tok)


if __name__ == "__main__":
    main()


def logged(fn):
    """Wrap fn with logging."""
    return fn


@logged
def greet(name):
    """Greet somebody by name."""
    return "hello " + name


@logged
class Greeter:
    """Greets people."""

    def __init__(self, name):
        self.name = name
