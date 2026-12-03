package main

import (
	"fmt"
	"os"
	"strings"
)

type cliOptions struct {
	full   bool
	format string
}

// Hand-rolled argument parsing (no flag package): trailing --options
// are popped and matched in a switch; the subcommands are plain words.
func parseArgs(args []string) (cliOptions, error) {
	if len(args) == 0 {
		return cliOptions{}, fmt.Errorf("missing source file")
	}
	options := cliOptions{}
	for len(args) > 1 && strings.HasPrefix(args[len(args)-1], "--") {
		flag := args[len(args)-1]
		args = args[:len(args)-1]
		switch flag {
		case "--full":
			options.full = true
		case "--plain", "--json":
			options.format = strings.TrimPrefix(flag, "--")
		default:
			return cliOptions{}, fmt.Errorf("unknown option %q", flag)
		}
	}
	if len(args) == 1 {
		return options, nil
	}
	// Subcommands are plain words, not flags: left for command_scan.
	switch args[1] {
	case "go":
		return options, nil
	case "show":
		return options, nil
	}
	return cliOptions{}, fmt.Errorf("unknown command %q", args[1])
}

func main() {
	_, err := parseArgs(os.Args[1:])
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(2)
	}
}
