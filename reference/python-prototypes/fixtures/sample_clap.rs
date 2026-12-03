use clap::{Arg, Command};

fn main() {
    let m = Command::new("demo")
        .arg(Arg::new("input").long("input").short('i'))
        .arg(Arg::new("output").long("output"))
        .arg(Arg::new("force").long("force").short('f'))
        .get_matches();
    let _ = m;
}
