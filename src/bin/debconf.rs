//! sigmaos-debconf — `debconf` port: run a command under debconf's
//! control, proxying the wire protocol between it and the frontend.

use sigmaos_debconf::db;
use sigmaos_debconf::frontend::{autoselect, confmodule::ConfModule, getopt, gettext};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // Split options from the command at the first non-option arg.
    // perl: /^-(o|f|p|-(owner|frontend|priority))$/ consumes the next
    // arg unconditionally; other /^-/ args go to @argv alone.
    let mut argv: Vec<String> = Vec::new();
    let mut command: Vec<String> = Vec::new();
    let mut x = 0usize;
    while x < args.len() {
        let a = &args[x];
        let is_opt_with_arg = a == "-o"
            || a == "-f"
            || a == "-p"
            || a == "--owner"
            || a == "--frontend"
            || a == "--priority";
        if is_opt_with_arg {
            argv.push(a.clone());
            x += 1;
            if x < args.len() {
                argv.push(args[x].clone());
            }
            x += 1;
            continue;
        }
        if a.starts_with('-') {
            argv.push(a.clone());
            x += 1;
            continue;
        }
        command = args[x..].to_vec();
        break;
    }

    let usage = format!(
        "{}{}",
        gettext("Usage: debconf [options] command [args]"),
        gettext("\n  -o,  --owner=package\t\tSet the package that owns the command.")
    );
    let g = getopt::config_getopt(&usage, true, &argv);

    // die "$usage\n" unless @command — trailing \n → no location, exit 255.
    if command.is_empty() {
        eprintln!("{}", usage);
        return ExitCode::from(255);
    }

    // Debconf::Db->load
    if let Err(e) = db::db_load() {
        eprint!("{}", e);
        return ExitCode::from(255);
    }

    let frontend = autoselect::make_frontend();
    autoselect::set_frontend(frontend.clone());
    let mut confmodule: ConfModule = autoselect::make_confmodule(&command);
    if let Some(owner) = g.owner {
        if !owner.is_empty() {
            confmodule.owner = owner;
        }
    }

    while confmodule.communicate() {}

    let code = confmodule.exitcode;
    frontend.borrow_mut().shutdown();
    confmodule.finish();
    db::db_save();
    ExitCode::from((code.rem_euclid(256)) as u8)
}
