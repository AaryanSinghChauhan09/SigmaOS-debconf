//! debconf-set-selections — update the selections database.
//!
//! Reads lines of "package question type value" from stdin and merges
//! them into the first writable selections path.

use sigmaos_debconf::{format_selections, load_selections, selections_paths, set_selection};
use std::io::{self, BufRead};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut sels = match load_selections() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("debconf-set-selections: {e}");
            return ExitCode::FAILURE;
        }
    };
    let stdin = io::stdin();
    let mut count = 0usize;
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                eprintln!("debconf-set-selections: {e}");
                return ExitCode::FAILURE;
            }
        };
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        // format: package question type value  (value may contain spaces)
        let mut parts = t.splitn(4, ' ');
        let (pkg, q, qtype, val) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or("").trim(),
        );
        if pkg.is_empty() || q.is_empty() || val.is_empty() {
            eprintln!("debconf-set-selections: bad line: {t}");
            return ExitCode::from(2);
        }
        set_selection(&mut sels, pkg, q, val, qtype);
        count += 1;
    }
    // write back to the first writable selections path (existing files
    // first, then the per-user fallback)
    let mut candidates = selections_paths();
    candidates.retain(|p| p.exists());
    if let Ok(h) = std::env::var("HOME") {
        candidates.push(std::path::PathBuf::from(h).join(".debconf/config.dat"));
    }
    let target = candidates
        .into_iter()
        .find(|p| std::fs::OpenOptions::new().append(true).open(p).is_ok() || !p.exists());
    let Some(path) = target else {
        eprintln!("debconf-set-selections: no writable selections path");
        return ExitCode::FAILURE;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, format_selections(&sels)) {
        Ok(()) => {
            eprintln!(
                "debconf-set-selections: {count} selection(s) -> {}",
                path.display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("debconf-set-selections: {e}");
            ExitCode::FAILURE
        }
    }
}
