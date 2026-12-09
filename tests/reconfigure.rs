//! AAA integration tests for dpkg-reconfigure.
//! Runs as non-root, so only pre-root-check paths are exercised
//! (getopt errors, cdebconf exec warning, root refusal).

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/dpkg-reconfigure")
}

fn run(args: &[&str]) -> (Vec<u8>, Vec<u8>, i32) {
    let out = Command::new(bin())
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

#[test]
fn non_root_is_refused() {
    // cargo test runs unprivileged → euid != 0
    if rustix::process::geteuid().as_raw() == 0 {
        return;
    }
    let (_, err, rc) = run(&["foo"]);
    assert_eq!(rc, 1);
    let e = String::from_utf8_lossy(&err);
    assert!(e.contains("must be run as root"), "{e}");
}

#[test]
fn no_packages_is_error_after_root_check() {
    if rustix::process::geteuid().as_raw() == 0 {
        return;
    }
    let (_, err, rc) = run(&[]);
    assert_eq!(rc, 1);
    let e = String::from_utf8_lossy(&err);
    // root check fires before the package check
    assert!(e.contains("must be run as root"), "{e}");
}

#[test]
fn unknown_option_shows_usage() {
    let (_, err, rc) = run(&["--bogus"]);
    assert_eq!(rc, 1);
    let e = String::from_utf8_lossy(&err);
    assert!(e.contains("Unknown option"), "{e}");
    assert!(e.contains("Usage:"), "{e}");
}

#[test]
fn cdebconf_env_missing_binary_warns() {
    if rustix::process::geteuid().as_raw() == 0 {
        return;
    }
    let out = Command::new(bin())
        .args(["foo"])
        .env("LC_ALL", "C")
        .env("DEBCONF_USE_CDEBCONF", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(e.contains("Can't exec"), "{e}");
    assert!(e.contains("must be run as root"), "{e}");
}

#[test]
fn no_reload_abbreviation_accepted() {
    // --norel must resolve to --no-reload (unique prefix of negation)
    // and still hit the root check, proving getopt succeeded.
    if rustix::process::geteuid().as_raw() == 0 {
        return;
    }
    let (_, err, rc) = run(&["--norel", "foo"]);
    assert_eq!(rc, 1);
    let e = String::from_utf8_lossy(&err);
    assert!(e.contains("must be run as root"), "{e}");
}
