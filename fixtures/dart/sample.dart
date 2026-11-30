// Sample Dart fixture for rrg tier-1 tests.

/// A tiny parser state holder.
class Parser {
  final String src;
  int pos = 0;

  Parser(this.src);

  /// Return the next token, or null at end of input.
  String? nextToken() {
    if (pos >= src.length) {
      return null;
    }
    return src[pos++];
  }
}

/// Double a number.
int double(int n) {
  return n * 2;
}
