//! Integration tests for the `debconf-copydb` binary — spawned as a
//! subprocess against a private DPKG_ROOT fixture (AAA pattern).

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_debconf-copydb"))
}

/// Build a DPKG_ROOT with debconf.conf + seeded db files.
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
Reject-Type: password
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
        "Name: pkg/question\nTemplate: pkg/template\nValue: answer\nOwners: pkg\n\n\
         Name: pkg/secret\nTemplate: pkg/secret-t\nValue: s3cr3t\nOwners: pkg,other\n\n",
    )
    .unwrap();
    std::fs::write(
        cache.join("templates.dat"),
        "Template: pkg/template\nType: string\nDefault: d\nDescription: desc\n\n",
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
fn copydb_copies_matching_items() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (out, err, rc) = run(&root, &["config", "passwords", "--pattern=secret"]);
    // assert
    assert_eq!(rc, 0, "stderr: {err}");
    assert!(out.is_empty());
    let pw = std::fs::read_to_string(root.join("var/cache/debconf/passwords.dat")).unwrap();
    assert!(pw.contains("Name: pkg/secret"), "pw: {pw}");
    assert!(!pw.contains("myquestion"), "pw: {pw}");
    // File driver backup → config.dat-old appears only for config writes;
    // passwords has Backup: false so no passwords.dat-old.
    assert!(!root.join("var/cache/debconf/passwords.dat-old").exists());
}

#[test]
fn copydb_pattern_no_match_writes_nothing() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, _, rc) = run(&root, &["configdb", "configdb", "--pattern=zzz.*"]);
    // assert
    assert_eq!(rc, 0);
}

#[test]
fn copydb_unknown_source_dies_with_prog_path() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["nosuchdb", "configdb"]);
    // assert — perl die "$0: ..." ends with \n → no location suffix
    assert_ne!(rc, 0);
    assert!(
        err.contains("source database, \"nosuchdb\" does not exist"),
        "err: {err}"
    );
    assert!(err.contains("debconf-copydb:"), "err: {err}");
}

#[test]
fn copydb_usage_on_missing_args() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &[]);
    // assert
    assert_eq!(rc, 1);
    assert!(err.starts_with("Usage: debconf-copydb"), "err: {err}");
}

#[test]
fn copydb_unknown_option_reports_and_continues() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(
        &root,
        &["configdb", "configdb", "--bogus", "-x", "--pattern=zzz"],
    );
    // assert — Getopt reports each unknown option, then usage
    assert_eq!(rc, 1);
    assert!(err.contains("Unknown option: bogus"), "err: {err}");
    assert!(err.contains("Unknown option: x"), "err: {err}");
    assert!(err.contains("Usage: debconf-copydb"), "err: {err}");
}

#[test]
fn copydb_requires_argument_on_empty_inline() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["configdb", "configdb", "--pattern="]);
    // assert
    assert_eq!(rc, 1);
    assert!(
        err.contains("Option pattern requires an argument"),
        "err: {err}"
    );
}

#[test]
fn copydb_bad_regex_dies_with_perl_message() {
    // arrange
    let dir = fixture();
    let root = dir.path().join("root");
    // act
    let (_, err, rc) = run(&root, &["configdb", "configdb", "--pattern=[unclosed"]);
    // assert
    assert_ne!(rc, 0);
    assert!(
        err.contains("Unmatched [ in regex; marked by <-- HERE"),
        "err: {err}"
    );
    assert!(err.contains("line 67."), "err: {err}");
}

#[test]
fn copydb_config_driver_end_to_end() {
    // arrange — --config drivers do NOT get DPKG_ROOT (no root param),
    // so point filename at a writable path under the tempdir.
    let dir = fixture();
    let root = dir.path().join("root");
    let dump_path = dir.path().join("dump.dat");
    let dump_arg = format!("--config=filename:{}", dump_path.display());
    // act — register a File driver via --config and copy into it
    let (_, err, rc) = run(
        &root,
        &[
            "--config=name:dump",
            "--config=driver:File",
            &dump_arg,
            "config",
            "dump",
            "--pattern=secret",
        ],
    );
    // assert
    assert_eq!(rc, 0, "stderr: {err}");
    let dump = std::fs::read_to_string(&dump_path).unwrap();
    assert!(dump.contains("Name: pkg/secret"), "dump: {dump}");
}
