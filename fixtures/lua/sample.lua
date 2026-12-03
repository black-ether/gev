-- Sample Lua fixture for rrg tier-1 tests.
local Parser = {}

-- Create a parser over a string.
function Parser.new(src)
  local self = { src = src, pos = 0 }
  return self
end

-- Return the next token, or nil at end of input.
function Parser:next_token()
  if self.pos >= #self.src then
    return nil
  end
  local tok = self.src:sub(self.pos + 1, self.pos + 1)
  self.pos = self.pos + 1
  return tok
end

-- Double a number.
local function double(n)
  return n * 2
end
