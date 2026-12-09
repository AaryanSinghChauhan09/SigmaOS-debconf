//! `Debconf::Format::822` — config.dat/templates.dat record format.

use super::Entry;
use std::io::{BufRead, Write};

/// Result of one `Debconf::Format::822::read` call.
pub enum ReadResult {
    /// (name, entry) — perl returns `($name, \%ret)`.
    Record(String, Entry),
    /// perl `return` with undef — EOF or nameless record.
    None,
}

/// perl `\s` under byte semantics: [ \t\n\r\f\v].
fn is_perl_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `Debconf::Format::822::read($fh)` — reads one record.
/// `eof_hit` is set when a readline hits EOF (perl `eof` semantics:
/// true only after a read attempt fails).
pub fn read_record<R: BufRead>(fh: &mut R, eof_hit: &mut bool) -> ReadResult {
    let mut name: Option<String> = None;
    let mut entry = Entry::default();
    let mut invars = false;

    loop {
        let mut line = Vec::new();
        match fh.read_until(b'\n', &mut line) {
            Ok(0) => {
                *eof_hit = true;
                break;
            }
            Ok(_) => {}
            Err(_) => {
                *eof_hit = true;
                break;
            }
        }
        // chomp — removes only the trailing "\n" ($/ = "\n").
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.is_empty() {
            break; // blank line = record delimiter
        }

        if invars {
            if is_perl_space(line[0]) {
                // s/^\s+// then split /\s*=\s?/ limit 2
                let mut i = 0;
                while i < line.len() && is_perl_space(line[i]) {
                    i += 1;
                }
                let l = &line[i..];
                match find_eq(l) {
                    Some((ke, vstart)) => {
                        let var = String::from_utf8_lossy(&l[..ke]).into_owned();
                        let value = unescape_n(&l[vstart..]);
                        entry.variables.insert(var, value);
                    }
                    None => {
                        // split returns the whole string; $value is undef —
                        // perl warns on the s/// and stores undef. We store
                        // the empty string (undef stringifies identically on
                        // output paths exercised here).
                        let var = String::from_utf8_lossy(l).into_owned();
                        entry.variables.insert(var, String::new());
                    }
                }
                continue;
            } else {
                invars = false;
            }
        }

        // split /:\s?/ limit 2 — first colon, ONE optional \s after.
        let (key_raw, value_raw) = match find_colon(&line) {
            Some((k, v)) => (k, v),
            None => (&line[..], &[][..]),
        };
        let key = String::from_utf8_lossy(key_raw).to_ascii_lowercase();
        match key.as_str() {
            "owners" => {
                // raw value (no \\n unescape) split /,\s+/
                for owner in split_comma_ws(value_raw) {
                    entry.owners.insert(owner);
                }
            }
            "flags" => {
                for flag in split_comma_ws(value_raw) {
                    entry.flags.insert(flag, "true".to_string());
                }
            }
            "variables" => {
                invars = true;
            }
            "name" => {
                name = Some(String::from_utf8_lossy(value_raw).into_owned());
            }
            _ if !key.is_empty() => {
                entry.fields.insert(key, unescape_n(value_raw));
            }
            _ => {}
        }
    }

    match name {
        Some(n) => ReadResult::Record(n, entry),
        None => ReadResult::None,
    }
}

/// Find `:` + optional single \s; returns (key_bytes, value_bytes).
fn find_colon(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let pos = line.iter().position(|&b| b == b':')?;
    let mut vstart = pos + 1;
    if vstart < line.len() && is_perl_space(line[vstart]) {
        vstart += 1;
    }
    Some((&line[..pos], &line[vstart..]))
}

/// Variable split /\s*=\s?/ — key excludes \s* before '=', value skips
/// ONE optional \s after '='. Returns (key_end, value_start).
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
    String::from_utf8_lossy(&out).into_owned()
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
pub fn write_record<W: Write>(fh: &mut W, entry: &Entry, name: &str) -> std::io::Result<()> {
    writeln!(fh, "Name: {}", name)?;
    for (field, val) in &entry.fields {
        let v = val.replace('\n', "\\n");
        writeln!(fh, "{}: {}", ucfirst(field), v)?;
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
            let v = val.replace('\n', "\\n");
            writeln!(fh, " {} = {}", var, v)?;
        }
    }
    writeln!(fh)?;
    Ok(())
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
