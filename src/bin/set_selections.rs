//! debconf-set-selections — preseed the selections database.
//!
//! Input format (per debconf-set-selections(1)): one question per line,
//! `package question type value...`. `#` comments and blank lines are
//! ignored. A third field of `seen` only controls the seen flag.
//! Preseeding a value marks the question as seen by default.

use sigmaos_debconf::{
    format_selections, load_selections, selections_path, set_selection, Selection,
};
use std::io::{self, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut input = String::new();
    if let Err(e) = io::stdin().read_to_string(&mut input) {
        eprintln!("debconf-set-selections: {e}");
        return ExitCode::FAILURE;
    }

    let mut sels = match load_selections() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("debconf-set-selections: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut count = 0usize;
    for raw in input.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // package question type value...  (value may contain spaces)
        let mut parts = line.splitn(4, char::is_whitespace);
        let (pkg, q, qtype, val) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or("").trim(),
        );
        if pkg.is_empty() || q.is_empty() || qtype.is_empty() {
            eprintln!("debconf-set-selections: bad line: {line}");
            return ExitCode::from(2);
        }
        if qtype == "seen" {
            // Only control the seen flag; the value is val if present.
            upsert(&mut sels, pkg, q, val, "seen");
        } else {
            if val.is_empty() {
                eprintln!("debconf-set-selections: missing value: {line}");
                return ExitCode::from(2);
            }
            set_selection(&mut sels, pkg, q, val);
            mark_seen(&mut sels, pkg, q);
        }
        count += 1;
    }
    if count == 0 {
        eprintln!("debconf-set-selections: no selections on stdin");
        return ExitCode::from(2);
    }

    let path = selections_path();
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("debconf-set-selections: {e}");
            return ExitCode::FAILURE;
        }
    }
    // Atomic write: temp file in the same dir, then rename.
    let tmp = path.with_extension("dat.new");
    match std::fs::write(&tmp, format_selections(&sels)).and_then(|_| std::fs::rename(&tmp, &path))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("debconf-set-selections: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Upsert preserving an existing value when the `seen` pseudo-type
/// supplies none.
fn upsert(sels: &mut Vec<Selection>, pkg: &str, q: &str, val: &str, _seen: &str) {
    if val.is_empty() {
        if !sels.iter().any(|s| s.package == pkg && s.question == q) {
            sels.push(Selection {
                package: pkg.to_string(),
                question: q.to_string(),
                template: format!("{pkg}/{q}"),
                value: String::new(),
                has_value: false,
                owners: pkg.to_string(),
                flags: String::new(),
                variables: Vec::new(),
            });
        }
        mark_seen(sels, pkg, q);
    } else {
        set_selection(sels, pkg, q, val);
        mark_seen(sels, pkg, q);
    }
}

fn mark_seen(sels: &mut Vec<Selection>, pkg: &str, q: &str) {
    if let Some(s) = sels
        .iter_mut()
        .find(|s| s.package == pkg && s.question == q)
    {
        if !s.flags.split(',').any(|f| f.trim() == "seen") {
            s.flags = if s.flags.is_empty() {
                "seen".to_string()
            } else {
                format!("{}, seen", s.flags)
            };
        }
    }
}
