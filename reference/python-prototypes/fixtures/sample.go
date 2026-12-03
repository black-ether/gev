package main

import "flag"

func main() {
	name := flag.String("name", "world", "name to greet")
	count := flag.Int("count", 1, "how many times")
	verbose := flag.Bool("verbose", false, "noisy output")
	flag.Parse()
	_ = name
	_ = count
	_ = verbose
}
