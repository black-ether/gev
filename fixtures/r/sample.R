# Sample R fixture for rrg tier-1 tests.

# Create a parser over a string.
new_parser <- function(src) {
  list(src = src, pos = 0)
}

# Return the next token, or NULL at end of input.
next_token <- function(p) {
  if (p$pos >= nchar(p$src)) {
    return(NULL)
  }
  tok <- substr(p$src, p$pos + 1, p$pos + 1)
  p$pos <- p$pos + 1
  tok
}

# Double a number.
double <- function(n) {
  n * 2
}
