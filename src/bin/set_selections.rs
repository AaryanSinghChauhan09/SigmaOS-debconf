//! debconf-set-selections — preseed the debconf database.
//!
//! Byte-compatible port of the perl tool (debconf 1.5.x):
//! `debconf-set-selections [-vcu] [file]` — reads `owner label type
//! content` lines (with `\`-continuations), creates dummy templates
//! for unknown labels, sets values and the seen flag unless -u.

use sigmaos_debconf::db::{self, question::Question, template::Template};
use std::cell::Cell;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "Usage: debconf-set-selections [-vcu] [file]\n  -v, --verbose     verbose output\n  -c, --checkonly   only check the input file format\n  -u, --unseen      do not set the 'seen' flag when preseeding values\n";

const KNOWNTYPES: [&str; 8] = [
    "select",
    "boolean",
    "string",
    "multiselect",
    "note",
    "password",
    "text",
    "title",
];
const KNOWNFLAGS: [&str; 1] = ["seen"];

thread_local! {
    static VERBOSE: Cell<bool> = const { Cell::new(false) };
    static UNSEEN: Cell<bool> = const { Cell::new(false) };
    static CHECKONLY: Cell<bool> = const { Cell::new(false) };
    static ERRORS: Cell<u32> = const { Cell::new(0) };
}

fn usage() -> ! {
    eprint!("{}", USAGE);
    std::process::exit(1);
}

fn info(msg: &str) {
    if VERBOSE.with(|v| v.get()) {
        eprintln!("info: {}", msg);
    }
}

fn warning(msg: &str) {
    eprintln!("warning: {}", msg);
}

fn error(msg: &str) {
    eprintln!("error: {}", msg);
    ERRORS.with(|e| e.set(e.get() + 1));
}

/// perl `$0` — resolved argv0 path via PATH.
fn prog_name() -> String {
    let argv0 = std::env::args_os()
        .next()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_else(|| "debconf-set-selections".to_string());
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

/// perl `warn $!` — strerror(errno) + ` at PROG line N.`
fn warn_bang(prog: &str, line: u32, err: &std::io::Error) {
    let mut msg = err.to_string();
    // io::Error Display appends " (os error N)"; perl $! is bare strerror
    if let Some(idx) = msg.rfind(" (os error ") {
        msg.truncate(idx);
    }
    eprintln!("{} at {} line {}.", msg, prog, line);
}

/// `Can't call method "$m" on an undefined value at PROG line N.`
fn cant_call(prog: &str, method: &str, line: u32) -> ! {
    eprintln!(
        "Can't call method \"{}\" on an undefined value at {} line {}.",
        method, prog, line
    );
    std::process::exit(255);
}

/// mungeline — chomp + strip one trailing CR.
fn mungeline(line: &mut Vec<u8>) {
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
}

/// perl `\s` = [\t\n\r\f\v ] — used by the parse regex.
fn is_perl_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `/^\s*(\S+)(?:\s+(\S+))?(?:\s+(\S+))?(?:\s+(.*))?$/`-equivalent:
/// returns (owner, label, type, content) with content defaulting to
/// "" — all None when fewer than 3 tokens (perl regex fails).
fn parse_line(line: &[u8]) -> (Option<String>, Option<String>, Option<String>, String) {
    let mut i = 0usize;
    while i < line.len() && is_perl_space(line[i]) {
        i += 1;
    }
    let tok = |i: &mut usize| -> Option<(usize, usize)> {
        while *i < line.len() && is_perl_space(line[*i]) {
            *i += 1;
        }
        if *i >= line.len() {
            return None;
        }
        let s = *i;
        while *i < line.len() && !is_perl_space(line[*i]) {
            *i += 1;
        }
        Some((s, *i))
    };
    let lossy = |a: usize, b: usize| String::from_utf8_lossy(&line[a..b]).into_owned();
    let Some((s1, e1)) = tok(&mut i) else {
        return (None, None, None, String::new());
    };
    let owner = lossy(s1, e1);
    let Some((s2, e2)) = tok(&mut i) else {
        return (None, None, None, String::new());
    };
    let label = lossy(s2, e2);
    let Some((s3, e3)) = tok(&mut i) else {
        return (None, None, None, String::new());
    };
    let typ = lossy(s3, e3);
    // content: `(?:\s(.*))?` — exactly ONE whitespace then the rest.
    let content = if i < line.len() && is_perl_space(line[i]) {
        lossy(i + 1, line.len())
    } else {
        String::new()
    };
    let _ = e1;
    let _ = e2;
    let _ = e3;
    (Some(owner), Some(label), Some(typ), content)
}

fn load_answer(owner: &str, label: &str, typ: &str, content: &str, prog: &str) {
    info(&format!("Loading answer for '{}'", label));

    let mut template = Template::get(label);
    if template.is_none() {
        template = Template::new(label, owner, typ);
        let t = template.unwrap_or_else(|| cant_call(prog, "description", 47));
        t.set_field("description", "Dummy template");
        t.set_field(
            "extended_description",
            "This is a fake template used to pre-seed the debconf database. If you are seeing this, something is probably wrong.",
        );
        template = Some(t);
    }
    let t = template.unwrap();
    t.set_field("type", typ);

    let Some(question) = Question::get(label) else {
        error(&format!("Cannot find a question for {}", label));
        return;
    };
    question.addowner(owner, typ);
    question.set_value(content);
    if !UNSEEN.with(|u| u.get()) {
        question.set_flag("seen", "true");
    }
}

fn set_flag(_owner: &str, label: &str, flag: &str, content: &str) {
    info(&format!("Setting {} flag", flag));
    let Some(question) = Question::get(label) else {
        error(&format!("Cannot find a question for {}", label));
        return;
    };
    question.set_flag(flag, content);
}

/// ok_format — returns true when the line should be processed.
fn ok_format(
    owner: Option<&str>,
    label: Option<&str>,
    _content: &str,
    typ: &str,
    line_no: u64,
    raw: &[u8],
) -> bool {
    if owner.is_none() || label.is_none() {
        // content is never undef here ('' assigned); perl checks it too
        error(&format!(
            "parse error on line {}: '{}'",
            line_no,
            String::from_utf8_lossy(raw)
        ));
        return false;
    }
    if !KNOWNTYPES.contains(&typ) && !KNOWNFLAGS.contains(&typ) {
        warning(&format!("Unknown type {}, skipping line {}", typ, line_no));
        return false;
    }
    true
}

/// Read one logical line set (with `\` continuations) from `input`.
/// Returns the munged bytes and advances `line_no` per physical line.
/// perl `!eof` — false when the handle has no more data.
fn read_logical<R: BufRead>(input: &mut R, line_no: &mut u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    let n = input.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    *line_no += 1;
    mungeline(&mut buf);
    // while (/\\$/ && !eof)
    while buf.last() == Some(&b'\\') && !input.fill_buf()?.is_empty() {
        buf.pop(); // s/\\$//
        let mut next = Vec::new();
        let n2 = input.read_until(b'\n', &mut next)?;
        if n2 == 0 {
            break;
        }
        *line_no += 1;
        mungeline(&mut next);
        buf.extend_from_slice(&next);
    }
    Ok(Some(buf))
}

fn process_input<R: BufRead>(input: &mut R, prog: &str, line_no: &mut u64) {
    while let Ok(Some(line)) = read_logical(input, line_no) {
        // next if /^\s*$/ || /^\s*\#/
        let mut i = 0usize;
        while i < line.len() && is_perl_space(line[i]) {
            i += 1;
        }
        if i >= line.len() || line[i] == b'#' {
            continue;
        }
        let (owner, label, typ, content) = parse_line(&line);
        let typ = typ.unwrap_or_default();
        if !ok_format(
            owner.as_deref(),
            label.as_deref(),
            &content,
            &typ,
            *line_no,
            &line,
        ) {
            continue;
        }
        let (owner, label) = (owner.unwrap(), label.unwrap());
        if KNOWNFLAGS.contains(&typ.as_str()) {
            info(&format!("Trying to set '{}' flag to '{}'", typ, content));
            set_flag(&owner, &label, &typ, &content);
        } else {
            info(&format!(
                "Trying to set '{}' [{}] to '{}'",
                label, typ, content
            ));
            load_answer(&owner, &label, &typ, &content, prog);
        }
    }
}

fn main() -> ExitCode {
    let prog = prog_name();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // Getopt::Long: verbose|v checkonly|c unseen|u — flags, no args.
    // auto_abbrev, case-insensitive, permute, `--`, `+opt`, `-long`.
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut opts = true;
    let mut getopt_failed = false;
    while i < args.len() {
        let a = args[i].clone();
        if opts {
            if a == "--" {
                opts = false;
                i += 1;
                continue;
            }
            let stripped = if let Some(r) = a.strip_prefix("--") {
                Some((r, true))
            } else if let Some(r) = a.strip_prefix('-') {
                Some((r, false))
            } else {
                a.strip_prefix('+').map(|r| (r, false))
            };
            if let Some((rest, _dbl)) = stripped {
                if !rest.is_empty() {
                    let (name_part, has_eq) = match rest.find('=') {
                        Some(p) => (&rest[..p], true),
                        None => (rest, false),
                    };
                    let lower = name_part.to_ascii_lowercase();
                    // resolve: single char → v/c/u; else unique
                    // case-insensitive prefix of verbose/checkonly/unseen
                    let resolved: Option<&'static str> = match lower.as_str() {
                        "v" => Some("verbose"),
                        "c" => Some("checkonly"),
                        "u" => Some("unseen"),
                        _ => {
                            let m: Vec<&'static str> = ["verbose", "checkonly", "unseen"]
                                .iter()
                                .copied()
                                .filter(|c| c.starts_with(&lower))
                                .collect();
                            if m.len() == 1 {
                                Some(m[0])
                            } else {
                                None
                            }
                        }
                    };
                    // Getopt::Long prefers an exact single-char alias
                    // over prefix expansion when the name is one char —
                    // handled above. Multi-char names resolve to long.
                    let Some(opt) = resolved else {
                        eprintln!("Unknown option: {}", lower);
                        getopt_failed = true;
                        i += 1;
                        continue;
                    };
                    if has_eq {
                        // flags take no argument — message uses the
                        // single-char name when the user typed one char
                        let shown = if name_part.len() == 1 {
                            lower.clone()
                        } else {
                            opt.to_string()
                        };
                        eprintln!("Option {} does not take an argument", shown);
                        getopt_failed = true;
                        i += 1;
                        continue;
                    }
                    match opt {
                        "verbose" => VERBOSE.with(|v| v.set(true)),
                        "checkonly" => CHECKONLY.with(|c| c.set(true)),
                        "unseen" => UNSEEN.with(|u| u.set(true)),
                        _ => unreachable!(),
                    }
                    i += 1;
                    continue;
                }
                // bare "-" is positional (stdin filename later)
                positional.push(a.clone());
                i += 1;
                continue;
            }
            positional.push(a.clone());
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    if getopt_failed {
        usage();
    }

    // unshift @ARGV, '-' unless @ARGV
    let mut files = positional;
    if files.is_empty() {
        files.push("-".to_string());
    }

    // { local $ENV{DEBCONF_NOWARNINGS}='yes' if $checkonly; Db->load }
    // `local` scopes the env var to the load block only.
    let checkonly = CHECKONLY.with(|c| c.get());
    if checkonly {
        std::env::set_var("DEBCONF_NOWARNINGS", "yes");
    }
    let load_result = db::db_load();
    if checkonly {
        std::env::remove_var("DEBCONF_NOWARNINGS");
    }
    if let Err(e) = load_result {
        eprint!("{}", e);
        return ExitCode::from(255);
    }

    // $. is per-filehandle: fresh for each opened file, but STDIN
    // keeps its counter across repeated `-` arguments.
    let mut stdin_line_no: u64 = 0;
    for filename in &files {
        if filename == "-" {
            let stdin = std::io::stdin();
            let mut lock = stdin.lock();
            process_input(&mut lock, &prog, &mut stdin_line_no);
            continue;
        }
        let f = match std::fs::File::open(Path::new(filename)) {
            Ok(f) => f,
            Err(e) => {
                warn_bang(&prog, 122, &e);
                continue;
            }
        };
        let mut reader = BufReader::new(f);
        let mut line_no: u64 = 0;
        process_input(&mut reader, &prog, &mut line_no);
    }

    if !checkonly {
        db::db_save();
    }

    if ERRORS.with(|e| e.get()) > 0 {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
