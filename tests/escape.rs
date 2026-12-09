//! AAA integration tests for the debconf-escape binary.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/debconf-escape")
}

fn run(args: &[&str], input: &[u8]) -> (Vec<u8>, Vec<u8>, i32) {
    let mut child = Command::new(bin())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Child may exit on a usage error before consuming all input —
    // EPIPE on write is not a test failure.
    let _ = child.stdin.take().unwrap().write_all(input);
    let out = child.wait_with_output().unwrap();
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

#[test]
fn escape_doubles_backslashes_and_newlines() {
    // Arrange
    let input = b"a\\b\nc\n";
    // Act
    let (out, err, rc) = run(&["-e"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"a\\\\b\\nc\\n");
    assert!(err.is_empty());
}

#[test]
fn unescape_reverses_sequences() {
    // Arrange
    let input = b"a\\nb\\tc\\\\d";
    // Act
    let (out, _, rc) = run(&["-u"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"a\nbtc\\d");
}

#[test]
fn backslash_before_newline_is_literal() {
    // Arrange — perl `.` never matches \n, so \\<LF> stays untouched.
    let input = b"p\\\nq";
    // Act
    let (out, _, rc) = run(&["-u"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"p\\\nq");
}

#[test]
fn trailing_lone_backslash_is_literal() {
    // Arrange
    let input = b"x\\";
    // Act
    let (out, _, rc) = run(&["-u"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"x\\");
}

#[test]
fn no_trailing_newline_escape_has_none() {
    // Arrange
    let input = b"noeol\\";
    // Act
    let (out, _, rc) = run(&["-e"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"noeol\\\\");
}

#[test]
fn both_flags_is_usage_error() {
    // Arrange
    // Act
    let (_, err, rc) = run(&["-e", "-u"], b"x");
    // Assert
    assert_eq!(rc, 1);
    let text = String::from_utf8_lossy(&err);
    assert!(text.starts_with("Usage: debconf-unescape"));
    assert!(text.contains("Exactly one of -e or -u must be used."));
}

#[test]
fn no_flags_is_usage_error() {
    // Arrange
    // Act
    let (_, err, rc) = run(&[], b"x");
    // Assert
    assert_eq!(rc, 1);
    assert!(String::from_utf8_lossy(&err).contains("Usage: debconf-unescape"));
}

#[test]
fn long_option_abbreviation_and_case() {
    // Arrange
    let input = b"a\\nb";
    // Act
    let (out, _, rc) = run(&["--ESC"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"a\\\\nb");
}

#[test]
fn unknown_option_reports_getopt_error() {
    // Arrange
    // Act
    let (_, err, rc) = run(&["-eu"], b"x");
    // Assert
    assert_eq!(rc, 1);
    let text = String::from_utf8_lossy(&err);
    assert!(text.starts_with("Unknown option: eu\n"));
    assert!(text.contains("Usage: debconf-unescape"));
}

#[test]
fn flag_with_argument_is_getopt_error() {
    // Arrange
    // Act
    let (_, err, rc) = run(&["--escape=x"], b"x");
    // Assert
    assert_eq!(rc, 1);
    assert!(String::from_utf8_lossy(&err).starts_with("Option escape does not take an argument"));
}

#[test]
fn non_options_are_permuted_and_ignored() {
    // Arrange
    // Act
    let (out, _, rc) = run(&["foo", "-e", "bar"], b"a\nb");
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"a\\nb");
}

#[test]
fn double_dash_terminates_options() {
    // Arrange — `-e` after `--` is a non-option, so no mode is selected.
    // Act
    let (_, err, rc) = run(&["--", "-e"], b"x");
    // Assert
    assert_eq!(rc, 1);
    assert!(String::from_utf8_lossy(&err).contains("Usage: debconf-unescape"));
}

#[test]
fn binary_input_passes_through() {
    // Arrange
    let input = b"a\xff\\nb\x00c\n";
    // Act
    let (out, _, rc) = run(&["-e"], input);
    // Assert
    assert_eq!(rc, 0);
    assert_eq!(out, b"a\xff\\\\nb\x00c\\n");
}
