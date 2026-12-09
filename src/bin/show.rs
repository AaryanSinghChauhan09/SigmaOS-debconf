//! debconf-show — list questions/templates state from debconf dbs.
//!
//! Byte-compatible port of the perl tool:
//! `debconf-show packagename [...] [--db=dbname]`,
//! `debconf-show --listowners [--db=dbname]`,
//! `debconf-show --listdbs`.

use sigmaos_debconf::db::{self, question::Question};
use std::io::Write;
use std::process::ExitCode;

const USAGE: &str = "Usage:\n    debconf-show packagename [...] [--db=dbname]\n    debconf-show --listowners [--db=dbname]\n    debconf-show --listdbs\n";

fn usage() -> ! {
    let _ = std::io::stderr().write_all(USAGE.as_bytes());
    std::process::exit(1);
}

/// perl `$0` resolved through PATH like the shebang interpreter sees it.
fn prog_name() -> String {
    let argv0 = std::env::args_os()
        .next()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_else(|| "debconf-show".to_string());
    if argv0.contains('/') {
        return argv0;
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join(&argv0);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    argv0
}

fn main() -> ExitCode {
    let prog = prog_name();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // GetOptions("db=s","listowners","listdbs")
    let mut db_arg = String::new();
    let mut listowners = false;
    let mut listdbs = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut opts = true;
    let mut failed = false;
    while i < args.len() {
        let a = args[i].clone();
        if opts && a == "--" {
            opts = false;
            i += 1;
            continue;
        }
        if opts && a.len() > 1 && a.starts_with('-') {
            let rest = if let Some(r) = a.strip_prefix("--") {
                r
            } else {
                &a[1..]
            };
            let (name_part, eq_val) = match rest.find('=') {
                Some(p) => (&rest[..p], Some(rest[p + 1..].to_string())),
                None => (rest, None),
            };
            let lower = name_part.to_ascii_lowercase();
            // auto_abbrev over {db, listowners, listdbs}, ci
            let cands: Vec<&'static str> = ["db", "listowners", "listdbs"]
                .iter()
                .copied()
                .filter(|c| c.starts_with(&lower))
                .collect();
            let exact = ["db", "listowners", "listdbs"]
                .iter()
                .copied()
                .find(|c| *c == lower);
            let resolved = exact.or(if cands.len() == 1 {
                Some(cands[0])
            } else {
                None
            });
            let Some(opt) = resolved else {
                if cands.len() > 1 {
                    // Getopt::Long: "Option X is ambiguous (a, b)"
                    // candidates sorted alphabetically
                    let mut names: Vec<&str> = cands.clone();
                    names.sort_unstable();
                    eprintln!("Option {} is ambiguous ({})", lower, names.join(", "));
                } else {
                    eprintln!("Unknown option: {}", lower);
                }
                failed = true;
                i += 1;
                continue;
            };
            match opt {
                "db" => {
                    // =s requires an argument
                    let val = match eq_val {
                        Some(v) if !v.is_empty() => v,
                        Some(_) => {
                            eprintln!("Option db requires an argument");
                            failed = true;
                            i += 1;
                            continue;
                        }
                        None => {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("Option db requires an argument");
                                failed = true;
                                break;
                            }
                            args[i].clone()
                        }
                    };
                    db_arg = val;
                }
                "listowners" | "listdbs" => {
                    if let Some(v) = eq_val {
                        if !v.is_empty() {
                            eprintln!("Option {} does not take an argument", opt);
                            failed = true;
                            i += 1;
                            continue;
                        }
                    }
                    if opt == "listowners" {
                        listowners = true;
                    } else {
                        listdbs = true;
                    }
                }
                _ => unreachable!(),
            }
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    if failed {
        usage();
    }

    let packages: Vec<String> = if listowners || listdbs {
        Vec::new()
    } else {
        if positional.is_empty() {
            usage();
        }
        positional
    };

    // Debconf::Db->load(readonly => 'true')
    if let Err(e) = db::db_load_defaults(&[("readonly", "true")]) {
        eprint!("{}", e);
        return ExitCode::from(255);
    }

    let conf_name = db::config::config_value("config");

    // sub tree — recursive Stack descent with accumulated prefix
    fn tree(node: &str, prefix: &str) {
        let Some(driver) = db::driver(node) else {
            return;
        };
        let name = driver.name().to_string();
        let string = format!("{}{}", prefix, name);
        println!("{}", string);
        if !driver.stack_children().is_empty() {
            let child_prefix = format!("{}/", string);
            for child in driver.stack_children() {
                tree(child.name(), &child_prefix);
            }
        }
    }

    if !db_arg.is_empty() {
        match db::driver(&db_arg) {
            Some(d) => db::set_config_db(d),
            None => {
                eprintln!("{}: unknown database at {} line 60.", db_arg, prog);
                return ExitCode::from(255);
            }
        }
    }

    let questions = Question::iterator();

    if listdbs {
        tree(&conf_name, "");
    } else if !packages.is_empty() {
        for q in &questions {
            // perl: foreach package { if grep{eq} split(/, /,owners)
            // → print } — NO break: a question matching several
            // packages prints once per package.
            for package in &packages {
                if !q.owners().iter().any(|o| o == package) {
                    continue;
                }
                if q.flag("seen").as_deref() == Some("true") {
                    print!("* ");
                } else {
                    print!("  ");
                }
                print!("{}:", q.name());
                let qtype = q.field("type").unwrap_or_default();
                if qtype == "password" {
                    print!(" (password omitted)");
                } else {
                    let v = q.value();
                    if !v.is_empty() {
                        print!(" {}", v);
                    }
                }
                println!();
            }
        }
    } else if listowners {
        let mut seen = std::collections::HashSet::new();
        for q in &questions {
            for owner in q.owners() {
                if seen.insert(owner.clone()) {
                    println!("{}", owner);
                }
            }
        }
    }

    ExitCode::SUCCESS
}
