// Sample Rust fixture for the P0 tree-sitter smoke test.
// Exercises: a use/import, a struct, an impl block, a free function,
// a doc comment, and a line comment — the node kinds P1 will map to sections.

use std::collections::HashMap;

/// A tiny parser state holder.
pub struct Parser {
    /// Source text being parsed.
    src: String,
    pos: usize,
}

// Line comment attached to the impl below.
impl Parser {
    /// Create a new parser over `src`.
    pub fn new(src: String) -> Self {
        Self { src, pos: 0 }
    }

    pub fn next_token(&mut self) -> Option<String> {
        if self.pos >= self.src.len() {
            return None;
        }
        let rest = &self.src[self.pos..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let tok = rest[..end].to_string();
        self.pos += end;
        Some(tok)
    }
}

fn main() {
    let mut p = Parser::new("hello world".to_string());
    let mut seen: HashMap<String, usize> = HashMap::new();
    while let Some(tok) = p.next_token() {
        *seen.entry(tok).or_insert(0) += 1;
    }
    println!("{seen:?}");
}

/// A trait for parsing.
pub trait Parsable {
    /// Parse the next token.
    fn parse(&mut self) -> Option<String>;
}

impl Parsable for Parser {
    fn parse(&mut self) -> Option<String> {
        self.next_token()
    }
}

mod helpers {
    /// Double a number.
    pub fn double(n: i32) -> i32 {
        n * 2
    }
}
