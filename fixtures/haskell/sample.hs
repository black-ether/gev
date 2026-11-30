-- Sample Haskell fixture for rrg tier-1 tests.
module Sample where

-- A tiny parser state holder.
data Parser = Parser
  { src :: String
  , pos :: Int
  }

-- Create a parser over a string.
newParser :: String -> Parser
newParser s =
  Parser s 0

-- Return the next token, or Nothing at end of input.
nextToken :: Parser -> Maybe (String, Parser)
nextToken (Parser s p)
  | p >= length s = Nothing
  | otherwise =
      let tok = [s !! p]
      in Just (tok, Parser s (p + 1))
