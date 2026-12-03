package main

import (
	"flag"
	"time"
)

func main() {
	// Package-level flags.
	name := flag.String("name", "world", "name to greet")
	flag.Bool("verbose", false, "noisy output")

	// FlagSet with a non-fs variable name.
	defaultCmd := flag.NewFlagSet("default", flag.ExitOnError)
	defaultCmd.Duration("sleep", 5*time.Second, "Sleep duration")

	// FlagSet with Var forms and a multi-line call (name on the opening line).
	handleCmd := flag.NewFlagSet("handle", flag.ExitOnError)
	handleCmd.Int("term-after", 0,
		"Terminate immediately after N signals.")
	var count int
	handleCmd.IntVar(&count, "count", 1, "how many times")
	flag.Func("other", "a custom flag value", func(s string) error { return nil })

	_ = name
	_ = defaultCmd
	_ = handleCmd
}
