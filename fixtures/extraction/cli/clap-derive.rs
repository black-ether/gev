use clap::{Parser, Subcommand};

#[derive(Parser)]
struct Cli {
    /// be loud
    #[arg(long, short)]
    verbose_flag: bool,
    #[arg(long = "lvl", default_value = "3")]
    level: u8,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    AddNote,
    ListAll,
}
