// Sample Go fixture for rrg tier-1 tests.

package sample

import (
	"fmt"
	"strings"
)

// Parser holds parse state.
type Parser struct {
	src string
	pos int
}

// NewParser creates a Parser over src.
func NewParser(src string) *Parser {
	return &Parser{src: src}
}

// NextToken returns the next token, or "" at end of input.
func (p *Parser) NextToken() string {
	if p.pos >= len(p.src) {
		return ""
	}
	tok := p.src[p.pos]
	p.pos++
	return tok
}

func main() {
	p := NewParser("hello")
	fmt.Println(strings.ToUpper(p.NextToken()))
}
