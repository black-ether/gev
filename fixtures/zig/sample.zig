// Sample Zig fixture for rrg tier-1 tests.
const std = @import("std");

// A tiny parser state holder.
const Parser = struct {
    src: []const u8,
    pos: usize,

    pub fn init(src: []const u8) Parser {
        return .{ .src = src, .pos = 0 };
    }

    /// Return the next token, or null at end of input.
    pub fn nextToken(self: *Parser) ?u8 {
        if (self.pos >= self.src.len) {
            return null;
        }
        const tok = self.src[self.pos];
        self.pos += 1;
        return tok;
    }
};

test "double doubles" {
    try std.testing.expectEqual(@as(i32, 4), double(2));
}

fn double(n: i32) i32 {
    return n * 2;
}
