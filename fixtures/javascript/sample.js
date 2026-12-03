// Sample JavaScript fixture for rrg tier-1 tests.
// Covers imports, a class with methods, arrow-function consts,
// an exported function, and a JSDoc comment.

import { readFile } from "node:fs";

/**
 * A tiny parser state holder.
 * Second sentence here.
 */
export class Parser {
  constructor(src) {
    this.src = src;
    this.pos = 0;
  }

  /**
   * Return the next token, or null at end of input.
   */
  nextToken() {
    if (this.pos >= this.src.length) {
      return null;
    }
    return this.src[this.pos++];
  }
}

// An arrow function stored in a const.
const double = (n) => {
  return n * 2;
};

// A plain function declaration.
export function main() {
  const p = new Parser("hello");
  return p.nextToken();
}
