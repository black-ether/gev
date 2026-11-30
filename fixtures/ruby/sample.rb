# Sample Ruby fixture for rrg tier-1 tests.
require "json"

# A tiny parser state holder.
class Parser
  def initialize(src)
    @src = src
    @pos = 0
  end

  # Return the next token, or nil at end of input.
  def next_token
    return nil if @pos >= @src.length
    tok = @src[@pos]
    @pos += 1
    tok
  end
end

module Helpers
  # Double a number.
  def self.double(n)
    n * 2
  end
end
