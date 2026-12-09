//! Integration tests for the `debconf-show` binary (AAA, subprocess).

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_debconf-show"))
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let cache = root.join("var/cache/debconf");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(
        root.join("etc/debconf.conf"),
        r#"Config: configdb
Templates: templatedb

Name: config
Driver: File
Mode: 644
Filename: /var/cache/debconf/config.dat

Name: passwords
Driver: File
Mode: 600
Backup: false
Required: false
Accept-Type: password
Filename: /var/cache/debconf/passwords.dat

Name: configdb
Driver: Stack
Stack: config, passwords

Name: templatedb
Driver: File
Mode: 644
Filename: /var/cache/debconf/templates.dat
"#,
    )
    .unwrap();
    std::fs::write(
        cache.join("config.dat"),
        "Name: app/pwq\nTemplate: app/pw-t\nOwners: app, other\nFlags: seen\n\n\
         Name: app/plain\nTemplate: app/plain-t\nValue: shown value\nOwners: app\n\n",
    )
    .unwrap();
    std::fs::write(
        cache.join("templates.dat"),
        "Name: app/pw-t\nType: password\nDefault: secretdefault\nDescription: pw\n\n\
         Name: app/plain-t\nType: string\nDefault: thedefault\nDescription: plain\n\n",
    )
    .unwrap();
    std::fs::write(cache.join("passwords.dat"), "").unwrap();
    dir
}

fn run(root: &Path, args: &[&str]) -> (String, String, i32) {
    let out = Command::new(bin())
        .args(args)
        .env("DPKG_ROOT", root)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

#[test]
fn show_listdbs_prints_stack_tree() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (out, _, rc) = run(&root, &["--listdbs"]);
    // assert
    assert_eq!(rc, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "configdb");
    assert!(lines.contains(&"configdb/config"));
    assert!(lines.contains(&"configdb/passwords"));
}

#[test]
fn show_package_marks_seen_and_omits_password() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (out, _, rc) = run(&root, &["app"]);
    // assert — order is hash-dependent upstream; compare sorted
    assert_eq!(rc, 0);
    let mut lines: Vec<&str> = out.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines[0], "  app/plain: shown value");
    assert_eq!(lines[1], "* app/pwq: (password omitted)");
}

#[test]
fn show_package_uses_template_default_when_no_value() {
    // arrange — app/noval has no Value field → template default
    let dir = fixture();
    let root = dir.path().join("root");
    std::fs::write(
        root.join("var/cache/debconf/config.dat"),
        "Name: app/noval\nTemplate: app/plain-t\nOwners: app\n\n",
    )
    .unwrap();
    // act
    let (out, _, rc) = run(&root, &["app"]);
    // assert
    assert_eq!(rc, 0);
    assert!(out.contains("app/noval: thedefault"), "out: {out}");
}

#[test]
fn show_listowners_dedupes() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (out, _, rc) = run(&root, &["--listowners"]);
    // assert
    assert_eq!(rc, 0);
    let mut owners: Vec<&str> = out.lines().collect();
    owners.sort_unstable();
    assert_eq!(owners, vec!["app", "other"]);
}

#[test]
fn show_unknown_db_dies_with_location() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["--db=nosuchdb", "app"]);
    // assert
    assert_eq!(rc, 255);
    assert!(err.contains("nosuchdb: unknown database"), "err: {err}");
    assert!(err.contains("debconf-show line 60."), "err: {err}");
}

#[test]
fn show_usage_without_args() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &[]);
    // assert
    assert_eq!(rc, 1);
    assert!(err.contains("Usage:"), "err: {err}");
}

#[test]
fn show_ambiguous_option_lists_candidates() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["--l"]);
    // assert
    assert_eq!(rc, 1);
    assert!(
        err.contains("Option l is ambiguous (listdbs, listowners)"),
        "err: {err}"
    );
}
