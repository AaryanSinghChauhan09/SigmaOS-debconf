//! debconf-get-selections — dump the selections database.
//!
//! No args: print all selections ("package question value" per line).
//! Two args: print the value for that package/question.

use sigmaos_debconf::load_selections;
use std::process::ExitCode;

fn main() -> ExitCode {
    let sels = match load_selections() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("debconf-get-selections: {e}");
            return ExitCode::FAILURE;
        }
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 2 {
        let v = sigmaos_debconf::get_selection(&sels, &args[0], &args[1]);
        match v {
            Some(val) => {
                println!("{val}");
                ExitCode::SUCCESS
            }
            None => ExitCode::FAILURE,
        }
    } else {
        for s in &sels {
            println!("{} {} {}", s.package, s.question, s.value);
        }
        ExitCode::SUCCESS
    }
}
