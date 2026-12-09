//! sigmaos-debconf-communicate — `debconf-communicate` port.
//!
//! Server side of the debconf protocol: reads command lines on stdin,
//! answers on stdout, exits with the status code of the last response.

use sigmaos_debconf::db;
use sigmaos_debconf::frontend::{autoselect, getopt};
use std::process::ExitCode;

/// perl `exit $code` — $code is the first field of `split(/ /, $ret, 2)`.
/// undef/empty/non-numeric → 0; leading numeric prefix wins; mod 256.
fn perl_exit_code(s: Option<&str>) -> u8 {
    let Some(s) = s else { return 0 };
    let t = s.trim_start();
    let mut end = 0;
    for (i, c) in t.char_indices() {
        if c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')) {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return 0;
    }
    t[..end].parse::<i64>().unwrap_or(0).rem_euclid(256) as u8
}

fn main() -> ExitCode {
    // Debconf::Db->load — die propagates as exit 255.
    if let Err(e) = db::db_load() {
        eprint!("{}", e);
        return ExitCode::from(255);
    }

    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // Debconf::Config->getopt("Usage: debconf-communicate [options] [package]")
    let usage = "Usage: debconf-communicate [options] [package]";
    let g = getopt::config_getopt(usage, false, &args);

    let frontend = autoselect::make_frontend();
    autoselect::set_frontend(frontend.clone());
    let mut confmodule = autoselect::make_confmodule(&[]);
    if let Some(owner) = g.positional.first() {
        confmodule.owner = owner.clone();
    }
    // `my $code=127` — only overwritten per processed line.
    let mut code: Option<String> = None;
    let mut saw_line = false;

    // Locks must NOT be held across process_command — element shows
    // (teletype prompts, dialog) read stdin/write stdout themselves
    // and a held StdinLock/StdoutLock deadlocks them.
    let mut line = String::new();
    let mut lineno: u64 = 0;
    loop {
        line.clear();
        // Scoped lock: buffered-ahead bytes stay in the shared buffer.
        let n = {
            use std::io::BufRead;
            std::io::stdin().lock().read_line(&mut line)
        };
        match n {
            Ok(0) | Err(_) => break,
            _ => {}
        }
        saw_line = true;
        lineno += 1;
        sigmaos_debconf::frontend::set_input_line(lineno);
        // perl: chomp; process_command($_); ($code,undef)=split(/ /,$ret,2)
        let ret = confmodule.process_command(&line);
        code = if ret.is_empty() {
            None // split of "" → empty list → $code = undef
        } else {
            Some(ret.split(' ').next().unwrap_or("").to_string())
        };
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "{}", ret);
        let _ = std::io::stdout().flush();
    }

    frontend.borrow_mut().shutdown();
    confmodule.finish();
    db::db_save();

    let code_num = if saw_line {
        perl_exit_code(code.as_deref())
    } else {
        127
    };
    ExitCode::from(code_num)
}
