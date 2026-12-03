use clap::{Arg, Command};

fn main() {
    let m = Command::new("notes")
        .subcommand(Command::new("get").arg(Arg::new("id")))
        .subcommand(Command::new("line").arg(Arg::new("spec")))
        .subcommand(Command::new("find").arg(Arg::new("pattern")))
        .get_matches();
    let _ = m;
}
