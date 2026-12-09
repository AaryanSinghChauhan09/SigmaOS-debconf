//! debconf-copydb — copy questions between debconf databases.
//!
//! Byte-compatible port of the perl tool (debconf 1.5.x):
//! `debconf-copydb sourcedb destdb [--pattern=regex] [--owner-pattern=regex]
//!   [--config=Field:value]` — --config accumulates driver definitions;
//! a second `name:` field finalizes the previous one via makedriver.

use sigmaos_debconf::db::{self, composite::BackupDriver, driver_by_name, makedriver, Driver};
use std::io::Write;
use std::process::ExitCode;
use std::rc::Rc;

const USAGE: &str = "Usage: debconf-copydb sourcedb destdb [--pattern=pattern] [--owner-pattern=pattern] [--config=Foo:bar]\n";

fn usage(prog_err: &mut dyn Write) -> ! {
    let _ = prog_err.write_all(USAGE.as_bytes());
    std::process::exit(1);
}

/// perl `$0` — when invoked via PATH lookup the interpreter sees the
/// resolved script path.
fn prog_name() -> String {
    let argv0 = std::env::args_os()
        .next()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_else(|| "debconf-copydb".to_string());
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

/// Getopt::Long evals option callbacks: a `die` inside prints its
/// message (with ` at FILE line N.`) then GetOptions fails → the
/// caller's `|| usage()` runs. Emulates that for --config errors.
fn callback_die(msg: &str) -> ! {
    if msg.ends_with('\n') {
        eprint!("{}", msg);
    } else {
        eprintln!("{}", msg);
    }
    usage(&mut std::io::stderr());
}

/// perl regex compile failure → `die` message at the caller's line.
fn regex_die(pat: &str, line: u32, prog: &str) -> ! {
    eprintln!("{}", perl_regex_error(pat, line, prog));
    std::process::exit(255);
}

/// Best-effort transliteration of perl's "... in regex; marked by
/// <-- HERE in m/.../" diagnostics for common failure modes.
fn perl_regex_error(pat: &str, line: u32, prog: &str) -> String {
    if let Some(pos) = unclosed_class_pos(pat) {
        // perl marks just after the offending '['
        let mark = pos + 1;
        let (a, b) = pat.split_at(mark);
        return format!(
            "Unmatched [ in regex; marked by <-- HERE in m/{} <-- HERE {}/ at {} line {}.",
            a, b, prog, line
        );
    }
    format!(
        "Sequence in regex; marked by <-- HERE in m/{} <-- HERE {}/ at {} line {}.",
        pat, "", prog, line
    )
}

/// Position of a '[' that is never closed (perl reports the first).
fn unclosed_class_pos(pat: &str) -> Option<usize> {
    let b = pat.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'[' => {
                // find matching ] honoring escapes and leading ^/]
                let mut j = i + 1;
                if j < b.len() && b[j] == b'^' {
                    j += 1;
                }
                if j < b.len() && b[j] == b']' {
                    j += 1;
                }
                let mut closed = false;
                while j < b.len() {
                    match b[j] {
                        b'\\' => j += 2,
                        b']' => {
                            closed = true;
                            break;
                        }
                        _ => j += 1,
                    }
                }
                if !closed {
                    return Some(i);
                }
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// `--config=Field:value` callback state.
struct ConfigAcc {
    fields: Vec<(String, String)>,
}

impl ConfigAcc {
    fn new() -> Self {
        ConfigAcc { fields: Vec::new() }
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.fields
            .iter()
            .rev()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }
    /// config($field, $value) — split /\s*:\s*/ limit 2, tr/-/_/, lc.
    /// Err carries the full die-style message (caller adds usage).
    fn config(&mut self, arg: &str, prog: &str) -> Result<(), String> {
        // split /\s*:\s*/, $_[1], 2 — first colon with optional ws
        let (field_raw, value) = match arg.find(':') {
            Some(i) => {
                let mut f = arg[..i].trim().to_string();
                // \s* before colon already handled by trim; after colon
                let v = arg[i + 1..].trim_start().to_string();
                // tr/-/_/
                f = f.replace('-', "_");
                (f.to_ascii_lowercase(), v)
            }
            None => (arg.replace('-', "_").to_ascii_lowercase(), String::new()),
        };
        if field_raw.is_empty() {
            return Err(format!("Parse error: \"{}\" at {} line 30.", arg, prog));
        }
        if field_raw == "name" {
            if self.get("name").is_some() {
                // makedriver(%config) — may die (inside callback →
                // Getopt evals → message + usage + exit 1)
                self.flush()?;
            } else if !self.fields.is_empty() {
                driver::warn_pub(&[format!("ignoring command line config data before {}", arg)]);
            }
            self.fields.clear();
        }
        self.fields.push((field_raw, value));
        Ok(())
    }
    fn flush(&mut self) -> Result<(), String> {
        if self.fields.is_empty() {
            return Ok(());
        }
        let params: Vec<(String, String)> = self.fields.clone();
        makedriver(&params).map(|_| ())
    }
}

mod driver {
    pub use sigmaos_debconf::db::driver::warn as warn_pub;
}

fn main() -> ExitCode {
    let prog = prog_name();

    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    let mut pattern = ".*".to_string();
    let mut owner_pattern: Option<String> = None;
    let mut acc = ConfigAcc::new();
    let mut positional: Vec<String> = Vec::new();

    // Getopt::Long pass — defaults: auto_abbrev, case-insensitive,
    // permute, no bundling, `--` ends options. `-name` accepted like
    // `--name` (getopt_compat); `-p=val`/`-p val` work but `-pval`
    // is an unknown option named "pval".
    let mut i = 0usize;
    let mut opts = true;
    let mut getopt_failed = false;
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
            // resolve: exact long (ci) | exact short (ci) | unique
            // case-insensitive prefix of a long name
            let lower = name_part.to_ascii_lowercase();
            let resolved: Option<&'static str> = ["pattern", "config", "owner-pattern"]
                .iter()
                .copied()
                .find(|c| *c == lower)
                .or(match lower.as_str() {
                    "p" => Some("pattern"),
                    "c" => Some("config"),
                    _ => None,
                })
                .or_else(|| {
                    let m: Vec<&'static str> = ["pattern", "config", "owner-pattern"]
                        .iter()
                        .copied()
                        .filter(|c| c.starts_with(&lower))
                        .collect();
                    if m.len() == 1 {
                        Some(m[0])
                    } else {
                        None
                    }
                });
            let Some(opt) = resolved else {
                // Getopt::Long reports every unknown option, then
                // GetOptions returns false → usage.
                eprintln!("Unknown option: {}", name_part.to_ascii_lowercase());
                getopt_failed = true;
                i += 1;
                continue;
            };
            // =s requires an argument: inline nonempty or next arg
            let val = match eq_val {
                Some(v) if !v.is_empty() => v,
                Some(_) => {
                    eprintln!("Option {} requires an argument", opt);
                    getopt_failed = true;
                    i += 1;
                    continue;
                }
                None => {
                    i += 1;
                    if i >= args.len() {
                        eprintln!("Option {} requires an argument", opt);
                        getopt_failed = true;
                        break;
                    }
                    args[i].clone()
                }
            };
            match opt {
                "pattern" => pattern = val,
                "config" => {
                    if let Err(e) = acc.config(&val, &prog) {
                        callback_die(&e);
                    }
                }
                "owner-pattern" => owner_pattern = Some(val),
                _ => unreachable!(),
            }
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    if getopt_failed {
        usage(&mut std::io::stderr());
    }

    if acc.fields.iter().any(|(k, _)| !k.is_empty()) {
        if let Err(e) = acc.flush() {
            eprint!("{}", e);
            std::process::exit(255);
        }
    }

    let srcname = match positional.first() {
        Some(s) if !s.is_empty() => s.clone(),
        _ => usage(&mut std::io::stderr()),
    };
    let destname = match positional.get(1) {
        Some(s) if !s.is_empty() => s.clone(),
        _ => usage(&mut std::io::stderr()),
    };

    // Debconf::Db->load
    if let Err(e) = db::db_load() {
        eprint!("{}", e);
        std::process::exit(255);
    }

    let src = match driver_by_name(&srcname) {
        Some(d) => d,
        None => {
            eprintln!("{}: source database, \"{}\" does not exist", prog, srcname);
            std::process::exit(255);
        }
    };
    let dest = match driver_by_name(&destname) {
        Some(d) => d,
        None => {
            eprintln!(
                "{}: destination database, \"{}\" does not exist",
                prog, destname
            );
            std::process::exit(255);
        }
    };

    let copier = Rc::new(BackupDriver::with_dbs("copier", src.clone(), dest.clone()));

    let re = match regex::Regex::new(&pattern) {
        Ok(r) => r,
        Err(_) => regex_die(&pattern, 67, &prog),
    };
    let ore = match &owner_pattern {
        Some(p) => match regex::Regex::new(p) {
            Ok(r) => Some(r),
            Err(_) => regex_die(p, 72, &prog),
        },
        None => None,
    };

    for item in copier.iterator() {
        if !re.is_match(&item) {
            continue;
        }
        if let Some(ore) = &ore {
            let mut fit = false;
            for owner in src.owners(&item) {
                if ore.is_match(&owner) {
                    fit = true;
                }
            }
            if !fit {
                continue;
            }
        }
        copier.copy(&item, &src, &dest);
    }

    copier.shutdown();
    ExitCode::SUCCESS
}
