//! `Debconf::Format::822` — config.dat/templates.dat record format.
//!
//! Line-based reader (`local $/= "\n"`) with perl warning fidelity:
//! undef values in fields/variables/owners/flags produce
//! `Use of uninitialized value` diagnostics at the exact perl line
//! numbers, suffixed `, <FH> line|chunk N.` where N is `$.`.

use super::Entry;
use std::io::{BufRead, Write};

/// What a driver passes so warnings carry the right `$.`/handle label.
pub struct ReadCtx<'a> {
    /// perl filehandle display name: `__ANONIO__`, `STDIN`, or a path.
    pub fh_name: &'a str,
    /// `$.` — cumulative lines read from this handle so far.
    pub line_no: &'a mut u64,
}

/// Result of one `Debconf::Format::822::read` call.
pub enum ReadResult {
    /// (name, entry) — perl returns `($name, \%ret)`.
    Record(String, Entry),
    /// perl bare `return` — nameless record or EOF (empty list).
    None,
}

/// perl `\s` under byte semantics: [ \t\n\r\f\v].
fn is_perl_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn warn_uninit(var: &str, op: &str, file_line: u32, ctx: Option<&ReadCtx>) {
    let suffix = match ctx {
        Some(c) => format!(", <{}> line {}.", c.fh_name, c.line_no),
        None => String::new(),
    };
    eprintln!(
        "Use of uninitialized value {} in {} at /usr/share/perl5/Debconf/Format/822.pm line {}{}",
        var, op, file_line, suffix
    );
}

/// `Debconf::Format::822::read($fh)`.
pub fn read_record<R: BufRead>(fh: &mut R, ctx: &mut ReadCtx) -> ReadResult {
    let mut name: Option<String> = None;
    let mut entry = Entry::default();
    let mut invars = false;

    loop {
        let mut line = Vec::new();
        match fh.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        *ctx.line_no += 1;
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.is_empty() {
            break; // blank line = record delimiter
        }

        if invars {
            if is_perl_space(line[0]) {
                let mut i = 0;
                while i < line.len() && is_perl_space(line[i]) {
                    i += 1;
                }
                let l = &line[i..];
                match find_eq(l) {
                    Some((ke, vstart)) => {
                        let var = String::from_utf8_lossy(&l[..ke]).into_owned();
                        let value = unescape_n_opt(&l[vstart..]);
                        entry.variables.insert(var, value);
                    }
                    None => {
                        // split returns one element → $value undef →
                        // s/// warns (822.pm:38), stores undef.
                        let var = String::from_utf8_lossy(l).into_owned();
                        warn_uninit("$value", "substitution (s///)", 38, Some(ctx));
                        entry.variables.insert(var, None);
                    }
                }
                continue;
            } else {
                invars = false;
            }
        }

        // split /:\s?/ limit 2
        let (key_raw, value_raw): (&[u8], Option<&[u8]>) = match find_colon(&line) {
            Some((k, v)) => (k, Some(v)),
            None => (&line[..], None),
        };
        let key = String::from_utf8_lossy(key_raw).to_ascii_lowercase();
        match key.as_str() {
            "owners" => {
                let v = value_raw.unwrap_or(&[]);
                if value_raw.is_none() {
                    warn_uninit_split(50, ctx);
                }
                for owner in split_comma_ws(v) {
                    entry.owners.insert(owner);
                }
            }
            "flags" => {
                let v = value_raw.unwrap_or(&[]);
                if value_raw.is_none() {
                    warn_uninit_split(55, ctx);
                }
                for flag in split_comma_ws(v) {
                    entry.flags.insert(flag, "true".to_string());
                }
            }
            "variables" => {
                invars = true;
            }
            "name" => {
                name = value_raw.map(|v| String::from_utf8_lossy(v).into_owned());
            }
            _ if !key.is_empty() => match value_raw {
                Some(v) => {
                    entry.fields.insert(key, Some(unescape_n(v)));
                }
                None => {
                    warn_uninit("$value", "substitution (s///)", 66, Some(ctx));
                    entry.fields.insert(key, None);
                }
            },
            _ => {}
        }
    }

    match name {
        Some(n) => ReadResult::Record(n, entry),
        None => ReadResult::None,
    }
}

fn warn_uninit_split(line: u32, ctx: &mut ReadCtx) {
    let suffix = format!(", <{}> line {}.", ctx.fh_name, ctx.line_no);
    eprintln!(
        "Use of uninitialized value $value in split at /usr/share/perl5/Debconf/Format/822.pm line {}{}",
        line, suffix
    );
}

/// Find `:` + optional single \s; returns (key_bytes, value_bytes).
/// `None` value part means the line had no colon (perl: $value undef).
fn find_colon(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let pos = line.iter().position(|&b| b == b':')?;
    let mut vstart = pos + 1;
    if vstart < line.len() && is_perl_space(line[vstart]) {
        vstart += 1;
    }
    Some((&line[..pos], &line[vstart..]))
}

/// Variable split /\s*=\s?/ — key excludes \s* before '=', value skips
/// ONE optional \s after '='.
fn find_eq(l: &[u8]) -> Option<(usize, usize)> {
    let eq = l.iter().position(|&b| b == b'=')?;
    let mut ke = eq;
    while ke > 0 && is_perl_space(l[ke - 1]) {
        ke -= 1;
    }
    let mut vstart = eq + 1;
    if vstart < l.len() && is_perl_space(l[vstart]) {
        vstart += 1;
    }
    Some((ke, vstart))
}

/// `s/\\n/\n/g` — literal backslash-n → newline.
fn unescape_n(v: &[u8]) -> String {
    String::from_utf8_lossy(&unescape_n_bytes(v)).into_owned()
}

fn unescape_n_opt(v: &[u8]) -> Option<String> {
    Some(unescape_n(v))
}

fn unescape_n_bytes(v: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len());
    let mut i = 0;
    while i < v.len() {
        if v[i] == b'\\' && i + 1 < v.len() && v[i + 1] == b'n' {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(v[i]);
            i += 1;
        }
    }
    out
}

/// `split(/,\s+/, $value)` — comma + REQUIRED whitespace run.
fn split_comma_ws(v: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < v.len() {
        if v[i] == b',' {
            let mut j = i + 1;
            while j < v.len() && is_perl_space(v[j]) {
                j += 1;
            }
            if j > i + 1 {
                out.push(String::from_utf8_lossy(&v[start..i]).into_owned());
                start = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out.push(String::from_utf8_lossy(&v[start..]).into_owned());
    out
}

/// `Debconf::Format::822::write($fh, \%data, $name)`.
/// `line_no` is the writer's `$.`-equivalent for warning suffixes.
pub fn write_record<W: Write>(
    fh: &mut W,
    entry: &Entry,
    name: &str,
    fh_name: &str,
    line_no: &mut u64,
) -> std::io::Result<()> {
    writeln!(fh, "Name: {}", name)?;
    for (field, val) in &entry.fields {
        match val {
            Some(v) => {
                let v = v.replace('\n', "\\n");
                writeln!(fh, "{}: {}", ucfirst(field), v)?;
            }
            None => {
                // $val=~s/\n/\\n/g on undef (822.pm:84) then
                // print with undef (822.pm:85).
                warn_write("$val", "substitution (s///)", 84, fh_name, *line_no);
                warn_write_concat("$val", 85, fh_name, *line_no);
                writeln!(fh, "{}: ", ucfirst(field))?;
            }
        }
    }
    if !entry.owners.is_empty() {
        writeln!(
            fh,
            "Owners: {}",
            entry.owners.iter().cloned().collect::<Vec<_>>().join(", ")
        )?;
    }
    let flags: Vec<&String> = entry
        .flags
        .iter()
        .filter(|(_, v)| v.as_str() == "true")
        .map(|(k, _)| k)
        .collect();
    if !flags.is_empty() {
        writeln!(
            fh,
            "Flags: {}",
            flags
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )?;
    }
    if !entry.variables.is_empty() {
        writeln!(fh, "Variables:")?;
        for (var, val) in &entry.variables {
            match val {
                Some(v) => {
                    let v = v.replace('\n', "\\n");
                    writeln!(fh, " {} = {}", var, v)?;
                }
                None => {
                    warn_write("$val", "substitution (s///)", 101, fh_name, *line_no);
                    warn_write_concat("$val", 102, fh_name, *line_no);
                    writeln!(fh, " {} = ", var)?;
                }
            }
        }
    }
    writeln!(fh)?;
    Ok(())
}

fn warn_write(var: &str, op: &str, file_line: u32, _fh: &str, _n: u64) {
    // perl reports the last *input* handle (<STDIN> line $.), not the
    // output filehandle.
    eprintln!(
        "Use of uninitialized value {} in {} at /usr/share/perl5/Debconf/Format/822.pm line {}{}.",
        var,
        op,
        file_line,
        crate::frontend::input_loc_pub()
    );
}

fn warn_write_concat(var: &str, file_line: u32, _fh: &str, _n: u64) {
    eprintln!(
        "Use of uninitialized value {} in concatenation (.) or string at /usr/share/perl5/Debconf/Format/822.pm line {}{}.",
        var,
        file_line,
        crate::frontend::input_loc_pub()
    );
}

/// perl `ucfirst` under C locale — ASCII a-z only.
fn ucfirst(s: &str) -> String {
    let mut b = s.as_bytes().to_vec();
    if let Some(f) = b.first_mut() {
        if f.is_ascii_lowercase() {
            *f -= 32;
        }
    }
    String::from_utf8_lossy(&b).into_owned()
}

/// Marker type kept for API compatibility.
pub struct Format822;
