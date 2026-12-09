//! AAA integration tests for dpkg-preconfigure.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/dpkg-preconfigure")
}

/// Minimal DPKG_ROOT fixture: debconf.conf + empty dat files.
fn fixture() -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "pc-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("etc")).unwrap();
    std::fs::create_dir_all(dir.join("var/cache/debconf")).unwrap();
    std::fs::write(
        dir.join("etc/debconf.conf"),
        "Config: configdb\nTemplates: templatedb\n\n\
         Name: config\nDriver: File\nMode: 644\nFilename: /var/cache/debconf/config.dat\n\n\
         Name: templatedb\nDriver: File\nMode: 644\nFilename: /var/cache/debconf/templates.dat\n\n\
         Name: configdb\nDriver: Stack\nStack: config\n",
    )
    .unwrap();
    std::fs::write(dir.join("var/cache/debconf/config.dat"), "").unwrap();
    std::fs::write(dir.join("var/cache/debconf/templates.dat"), "").unwrap();
    std::fs::write(dir.join("var/cache/debconf/passwords.dat"), "").unwrap();
    dir
}

fn run(args: &[&str], stdin: &[u8], root: &std::path::Path) -> (Vec<u8>, Vec<u8>, i32) {
    let mut child = Command::new(bin())
        .args(args)
        .env("DPKG_ROOT", root)
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin);
    let out = child.wait_with_output().unwrap();
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

#[test]
fn no_debs_is_error() {
    let root = fixture();
    let (_, err, rc) = run(&[], b"", &root);
    assert_eq!(rc, 1);
    let e = String::from_utf8_lossy(&err);
    assert!(e.contains("must specify some debs to preconfigure"), "{e}");
}

#[test]
fn apt_empty_stdin_exits_zero() {
    let root = fixture();
    let (out, err, rc) = run(&["--apt"], b"", &root);
    assert_eq!(rc, 0, "stderr: {}", String::from_utf8_lossy(&err));
    assert!(out.is_empty());
}

#[test]
fn apt_blank_lines_only_exits_zero() {
    let root = fixture();
    // perl `push @debs, $_ if length $_` — only truly empty lines skip
    let (_, _, rc) = run(&["--apt"], b"\n\n", &root);
    assert_eq!(rc, 0);
}

#[test]
fn unknown_option_shows_usage() {
    let root = fixture();
    let (_, err, rc) = run(&["--bogus"], b"", &root);
    assert_eq!(rc, 1);
    let e = String::from_utf8_lossy(&err);
    assert!(e.contains("Unknown option"), "{e}");
    assert!(e.contains("Usage:"), "{e}");
}

#[test]
fn missing_apt_extracttemplates_warns_and_exits() {
    let root = fixture();
    // PATH without any apt-extracttemplates
    let empty_path = std::env::temp_dir().join(format!("pc-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty_path).unwrap();
    let mut child = Command::new(bin())
        .args(["--apt"])
        .env("DPKG_ROOT", &root)
        .env("LC_ALL", "C")
        .env("PATH", &empty_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(b"foo_1.0_amd64.deb\n");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code().unwrap_or(-1), 0);
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(
        e.contains("delaying package configuration, since apt-utils is not installed"),
        "{e}"
    );
}

#[test]
fn cdebconf_env_missing_binary_warns_and_continues() {
    let root = fixture();
    let (_, err, _) = run(&[], b"", &root);
    // With DEBCONF_USE_CDEBCONF set and no cdebconf binary, perl exec
    // warns "Can't exec" then continues to the normal path.
    let child = Command::new(bin())
        .env("DPKG_ROOT", &root)
        .env("LC_ALL", "C")
        .env("DEBCONF_USE_CDEBCONF", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(e.contains("Can't exec"), "{e}");
    let _ = err;
}
