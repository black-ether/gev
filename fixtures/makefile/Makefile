# Sample Makefile fixture for rrg tier-3 tests.
CC = cc
CFLAGS = -O2 -Wall

all: build test

build:
	$(CC) $(CFLAGS) -o rrg src/main.c

test:
	./rrg --version
	./rrg fixtures/rust/sample.rs

clean:
	rm -f rrg

.PHONY: all build test clean
