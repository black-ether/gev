<?php
// Sample PHP fixture for rrg tier-1 tests.

namespace Sample;

/**
 * A tiny parser state holder.
 */
class Parser {
    private string $src;
    private int $pos = 0;

    public function __construct(string $src) {
        $this->src = $src;
    }

    /**
     * Return the next token, or null at end of input.
     */
    public function nextToken(): ?string {
        if ($this->pos >= strlen($this->src)) {
            return null;
        }
        return $this->src[$this->pos++];
    }
}

// A plain function.
function double(int $n): int {
    return $n * 2;
}
