//! debconf-escape — escape/unescape debconf text on stdin.
//!
//! Byte-compatible port of the reference perl tool (debconf 1.5.x):
//! `-e` doubles backslashes and turns newlines into literal `\n`;
//! `-u` reverses `\n`→newline and `\x`→`x`. Getopt::Long semantics:
//! `-`/`+` prefixes, case-insensitive, auto-abbreviated long options,
//! permuting non-options, `--` terminator, flag options assign 1.

use std::io::{Read, Write};
use std::process::ExitCode;

const USAGE: &str = "Usage: debconf-unescape -e|-u < input-text
  -e, --escape      escape text
  -u, --unescape    unescape text

Exactly one of -e or -u must be used.
";

fn usage() -> ExitCode {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(USAGE.as_bytes());
    ExitCode::from(1)
}

/// Minimal Getopt::Long pass over raw byte argv (permute, `--`
/// terminator, `-`/`+` prefixes, case-insensitive, auto-abbrev).
/// Returns (escape, unescape) or the getopt error text.
fn parse_args(args: &[Vec<u8>]) -> Result<(bool, bool), Vec<u8>> {
    let mut escape = false;
    let mut unescape = false;
    let mut opts = true;
    for arg in args {
        if opts && arg.as_slice() == b"--" {
            opts = false;
            continue;
        }
        if !opts || arg.len() < 2 || (arg[0] != b'-' && arg[0] != b'+') {
            continue; // non-option: permuted away, ignored
        }
        let body = &arg[1..];
        // Getopt only treats '=' as a separator after a nonempty name;
        // "--=x" reports "=x" as the unknown option name.
        let (is_long, name, has_eq) = if body.first() == Some(&b'-') {
            let rest = &body[1..];
            match rest.iter().position(|&b| b == b'=') {
                Some(0) | None => (true, rest, false),
                Some(i) => (true, &rest[..i], true),
            }
        } else {
            match body.iter().position(|&b| b == b'=') {
                Some(0) | None => (false, body, false),
                Some(i) => (false, &body[..i], true),
            }
        };
        if is_long {
            let lower = name.to_ascii_lowercase();
            let matches: Vec<&[u8]> = [b"escape".as_slice(), b"unescape".as_slice()]
                .into_iter()
                .filter(|o| o.starts_with(&lower))
                .collect();
            let canon = match matches.as_slice() {
                [o] => *o,
                _ if matches.is_empty() => {
                    let mut m = b"Unknown option: ".to_vec();
                    m.extend_from_slice(name);
                    return Err(m);
                }
                _ => {
                    let mut m = b"Option ".to_vec();
                    m.extend_from_slice(name);
                    m.extend_from_slice(b" is ambiguous");
                    return Err(m);
                }
            };
            if has_eq {
                let mut m = b"Option ".to_vec();
                m.extend_from_slice(canon);
                m.extend_from_slice(b" does not take an argument");
                return Err(m);
            }
            if canon == b"escape" {
                escape = true;
            } else {
                unescape = true;
            }
        } else {
            if name.len() != 1 {
                let mut m = b"Unknown option: ".to_vec();
                m.extend_from_slice(name);
                return Err(m);
            }
            let c = name[0].to_ascii_lowercase();
            if c != b'e' && c != b'u' {
                let mut m = b"Unknown option: ".to_vec();
                m.extend_from_slice(name);
                return Err(m);
            }
            if has_eq {
                let mut m = b"Option ".to_vec();
                m.extend_from_slice(name);
                m.extend_from_slice(b" does not take an argument");
                return Err(m);
            }
            if c == b'e' {
                escape = true;
            } else {
                unescape = true;
            }
        }
    }
    Ok((escape, unescape))
}

fn escape_data(data: &[u8]) -> Vec<u8> {
    // while (<STDIN>): per line s/\\/\\\\/g; s/\n/\\n/g; print
    let mut out = Vec::with_capacity(data.len() * 2);
    for &b in data {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            _ => out.push(b),
        }
    }
    out
}

fn unescape_data(data: &[u8]) -> Vec<u8> {
    // split /(\\.)/ keeps separators; each "\x" piece (x != '\n') maps
    // 'n'->LF else x; everything else prints unchanged.
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\\' && i + 1 < data.len() && data[i + 1] != b'\n' {
            let c = data[i + 1];
            out.push(if c == b'n' { b'\n' } else { c });
            i += 2;
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

fn main() -> ExitCode {
    #[cfg(unix)]
    let args: Vec<Vec<u8>> = {
        use std::os::unix::ffi::OsStrExt;
        std::env::args_os()
            .skip(1)
            .map(|a| a.as_os_str().as_bytes().to_vec())
            .collect()
    };
    #[cfg(not(unix))]
    let args: Vec<Vec<u8>> = std::env::args().skip(1).map(|a| a.into_bytes()).collect();
    let (escape, unescape) = match parse_args(&args) {
        Ok(v) => v,
        Err(msg) => {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(&msg);
            let _ = err.write_all(b"\n");
            return usage();
        }
    };
    if escape == unescape {
        return usage();
    }
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return ExitCode::FAILURE;
    }
    let output = if escape {
        escape_data(&input)
    } else {
        unescape_data(&input)
    };
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&output);
    ExitCode::SUCCESS
}
