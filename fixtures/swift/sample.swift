// Sample Swift fixture for rrg tier-1 tests.
import Foundation

/// A tiny parser state holder.
public class Parser {
    private let src: String
    private var pos: Int = 0

    public init(src: String) {
        self.src = src
    }

    /// Return the next token, or nil at end of input.
    public func nextToken() -> String? {
        guard pos < src.count else {
            return nil
        }
        let index = src.index(src.startIndex, offsetBy: pos)
        pos += 1
        return String(src[index])
    }
}

/// Double a number.
public func double(_ n: Int) -> Int {
    return n * 2
}
