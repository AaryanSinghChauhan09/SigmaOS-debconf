//! AAA integration tests for debconf-communicate.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/sigmaos-debconf-communicate")
}

fn run(input: &[u8]) -> (Vec<u8>, Vec<u8>, i32) {
    let mut child = Command::new(bin())
        .arg("pkg")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input);
    let out = child.wait_with_output().unwrap();
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

#[test]
fn version_and_capb() {
    let (out, _, rc) = run(b"version\ncapb\n");
    assert_eq!(rc, 0);
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("0 2.0"));
    assert!(text.contains("0"));
}

#[test]
fn unknown_command_is_syntaxerror() {
    let (out, _, _) = run(b"boguscmd\n");
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("20 Unsupported command"));
}

#[test]
fn missing_question_is_badparams() {
    let (out, _, _) = run(b"get pkg/nope\n");
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("10 pkg/nope doesn't exist"));
}

#[test]
fn empty_input_exits_127() {
    let (_, _, rc) = run(b"");
    assert_eq!(rc, 127);
}
