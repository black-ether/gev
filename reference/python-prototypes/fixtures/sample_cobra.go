package main

import "github.com/spf13/cobra"

var rootCmd = &cobra.Command{Use: "notes"}

var addCmd = &cobra.Command{
	Use:   "add [title]",
	Short: "Add a note",
	Run: func(cmd *cobra.Command, args []string) {
	},
}

var listCmd = &cobra.Command{
	Use:   "list",
	Short: "List notes",
	Run: func(cmd *cobra.Command, args []string) {
	},
}

func main() {
	rootCmd.AddCommand(addCmd, listCmd)
	rootCmd.Execute()
}
