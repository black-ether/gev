// Sample C fixture for rrg tier-1 tests.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// A tiny parser state holder.
struct Parser {
    const char *src;
    int pos;
};

// Create a new parser over src.
struct Parser *parser_new(const char *src) {
    struct Parser *p = malloc(sizeof(*p));
    p->src = src;
    p->pos = 0;
    return p;
}

int main(void) {
    struct Parser *p = parser_new("hello");
    printf("%s\n", p->src);
    return 0;
}
