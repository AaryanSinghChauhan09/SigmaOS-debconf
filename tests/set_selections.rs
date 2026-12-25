//! Integration tests for the `debconf-set-selections` binary (AAA,
//! subprocess against a DPKG_ROOT fixture).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_debconf-set-selections"))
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

Name: templatedb
Driver: File
Mode: 644
Filename: /var/cache/debconf/templates.dat

Name: configdb
Driver: Stack
Stack: config
"#,
    )
    .unwrap();
    std::fs::write(
        cache.join("config.dat"),
        "Name: pkg/q1\nTemplate: pkg/t1\nValue: old\nOwners: pkg\nFlags: seen\n\n",
    )
    .unwrap();
    std::fs::write(
        cache.join("templates.dat"),
        "Name: pkg/t1\nType: string\nDefault: dflt\nDescription: desc\n\n",
    )
    .unwrap();
    dir
}

fn run(root: &Path, args: &[&str], input: &str) -> (String, String, i32) {
    let mut child = Command::new(bin())
        .args(args)
        .env("DPKG_ROOT", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    if let Err(err) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        if err.kind() != std::io::ErrorKind::BrokenPipe {
            panic!("failed writing stdin: {err}");
        }
    }
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn config_dat(root: &Path) -> String {
    std::fs::read_to_string(root.join("var/cache/debconf/config.dat")).unwrap()
}

#[test]
fn preseeds_new_question_with_dummy_template() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &[], "pkg new1 string hello world\n");
    // assert
    assert_eq!(rc, 0, "stderr: {err}");
    let cfg = config_dat(&root);
    assert!(cfg.contains("Name: new1\n"), "cfg: {cfg}");
    assert!(cfg.contains("Template: new1\n"), "cfg: {cfg}");
    assert!(cfg.contains("Value: hello world\n"), "cfg: {cfg}");
    assert!(cfg.contains("Owners: pkg\n"), "cfg: {cfg}");
    assert!(cfg.contains("Flags: seen\n"), "cfg: {cfg}");
    let tpl = std::fs::read_to_string(root.join("var/cache/debconf/templates.dat")).unwrap();
    assert!(tpl.contains("Name: new1\n"), "tpl: {tpl}");
    assert!(tpl.contains("Description: Dummy template\n"), "tpl: {tpl}");
}

#[test]
fn unseen_flag_skips_seen() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, _, rc) = run(&root, &["-u"], "pkg u1 string v\n");
    // assert
    assert_eq!(rc, 0);
    let cfg = config_dat(&root);
    let rec = cfg.split("\n\n").find(|r| r.contains("Name: u1")).unwrap();
    assert!(!rec.contains("Flags:"), "rec: {rec}");
}

#[test]
fn seen_flag_line_sets_flag_on_existing() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act — pkg/q1 exists; seen false removes it from Flags output
    let (_, _, rc) = run(&root, &[], "pkg pkg/q1 seen false\n");
    // assert
    assert_eq!(rc, 0);
    let cfg = config_dat(&root);
    let rec = cfg
        .split("\n\n")
        .find(|r| r.contains("Name: pkg/q1"))
        .unwrap();
    assert!(!rec.contains("Flags: seen"), "rec: {rec}");
}

#[test]
fn checkonly_does_not_save() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    let before = config_dat(&root);
    // act
    let (_, _, rc) = run(&root, &["-c"], "pkg c1 string v\n");
    // assert
    assert_eq!(rc, 0);
    assert_eq!(config_dat(&root), before);
}

#[test]
fn unknown_type_warns_and_skips() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &[], "pkg x1 frobnicate v\n");
    // assert
    assert_eq!(rc, 0);
    assert!(
        err.contains("warning: Unknown type frobnicate, skipping line 1"),
        "err: {err}"
    );
    assert!(!config_dat(&root).contains("Name: x1"));
}

#[test]
fn parse_error_on_short_line() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &[], "only two\n");
    // assert
    assert_eq!(rc, 1);
    assert!(
        err.contains("error: parse error on line 1: 'only two'"),
        "err: {err}"
    );
}

#[test]
fn missing_question_for_flag_is_error() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &[], "pkg ghost seen true\n");
    // assert
    assert_eq!(rc, 1);
    assert!(
        err.contains("error: Cannot find a question for ghost"),
        "err: {err}"
    );
}

#[test]
fn backslash_continuation_joins_lines() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, _, rc) = run(&root, &[], "pkg k1 string part1 \\\npart2\n");
    // assert
    assert_eq!(rc, 0);
    assert!(config_dat(&root).contains("Value: part1 part2"));
}

#[test]
fn verbose_prints_info() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, _) = run(&root, &["-v"], "pkg v1 string vv\n");
    // assert
    assert!(
        err.contains("info: Trying to set 'v1' [string] to 'vv'"),
        "err: {err}"
    );
    assert!(err.contains("info: Loading answer for 'v1'"), "err: {err}");
}

#[test]
fn missing_file_warns_and_continues() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["/nonexistent/file"], "");
    // assert — rc stays 0, warn goes to stderr
    assert_eq!(rc, 0);
    assert!(err.contains("No such file or directory at "), "err: {err}");
    assert!(err.contains("line 122."), "err: {err}");
}

#[test]
fn getopt_flag_with_equals_fails() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["-v=x"], "x\n");
    // assert
    assert_eq!(rc, 1);
    assert!(
        err.contains("Option v does not take an argument"),
        "err: {err}"
    );
}

#[test]
fn unknown_option_fails_with_usage() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["--bogus"], "x\n");
    // assert
    assert_eq!(rc, 1);
    assert!(err.contains("Unknown option: bogus"), "err: {err}");
    assert!(err.contains("Usage: debconf-set-selections"), "err: {err}");
}
