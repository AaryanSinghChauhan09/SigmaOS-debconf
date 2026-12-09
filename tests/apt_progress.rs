//! AAA integration tests for debconf-apt-progress.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/debconf-apt-progress")
}

fn run(args: &[&str]) -> (Vec<u8>, Vec<u8>, i32) {
    let out = Command::new(bin())
        .args(args)
        .env("DEBIAN_HAS_FRONTEND", "1")
        .env("LC_ALL", "C")
        .env_remove("DEBCONF_REDIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

#[test]
fn config_prints_env_contract() {
    let (out, err, rc) = run(&["--config"]);
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("DEBCONF_APT_PROGRESS_DB_REPLACE=\"$DEBCONF_DB_REPLACE\""));
    assert!(text.contains("DEBCONF_DB_OVERRIDE='Pipe{infd:none outfd:none}'"));
    assert!(text.contains("export DEBCONF_DB_REPLACE DEBCONF_DB_OVERRIDE"));
}

#[test]
fn mutex_and_pairing_validation() {
    let (_, err, rc) = run(&["--start", "--stop"]);
    assert_eq!(rc, 255);
    assert!(
        String::from_utf8_lossy(&err).contains("must use only one of --config, --start, or --stop")
    );

    let (_, err, rc) = run(&["--from", "5"]);
    assert_eq!(rc, 255);
    assert!(String::from_utf8_lossy(&err).contains("--from requires --to"));

    let (_, err, rc) = run(&["--to", "5"]);
    assert_eq!(rc, 255);
    assert!(String::from_utf8_lossy(&err).contains("--to requires --from"));

    let (_, err, rc) = run(&["--no-progress", "--start"]);
    assert_eq!(rc, 255);
    assert!(String::from_utf8_lossy(&err).contains("--no-progress cannot be used with"));
}

#[test]
fn getopt_unknown_and_bad_values_warn_but_run() {
    // Unknown option warns, stays positional, child exec fails -> rc 2.
    let (out, err, rc) = run(&["--bogus"]);
    assert_eq!(rc, 2);
    let err = String::from_utf8_lossy(&err);
    assert!(err.contains("Unknown option: bogus"));
    // With stdin at EOF the confmodule client emits undef warnings.
    assert!(err.contains("ConfModule.pm line 133"));
    let _ = out;

    // `=i` rejects non-integers; with --to also given, $to stays defined
    // and the pairing check dies before any child runs.
    let (_, err, rc) = run(&["--from", "x", "--to", "9"]);
    assert_eq!(rc, 255);
    assert!(String::from_utf8_lossy(&err).contains("Value \"x\" invalid for option from"));
    assert!(String::from_utf8_lossy(&err).contains("--to requires --from"));

    // `--from x` alone: both undef -> progress path execs "--from" -> rc 2.
    let (_, err, rc) = run(&["--from", "x"]);
    assert_eq!(rc, 2);
    assert!(String::from_utf8_lossy(&err).contains("Value \"x\" invalid for option from"));
}

#[test]
fn exec_failure_exits_errno() {
    // Command that does not exist -> child die exits $! (ENOENT=2).
    let (_, err, rc) = run(&["definitely-not-a-real-command-xyz"]);
    assert_eq!(rc, 2);
    assert!(String::from_utf8_lossy(&err).contains("ConfModule.pm"));
}

/// Spawn with a socketpair as the debconf channel: the mock frontend
/// thread answers every command with `0 ok` (priority -> `0 high`).
/// Returns the child's exit code plus every protocol line emitted.
fn run_with_frontend(args: &[&str]) -> (i32, Vec<String>) {
    // One duplex socketpair: the child's stdin and stdout share end `a`;
    // the mock frontend reads/writes peer `b`.
    let (a, b) = UnixStream::pair().unwrap();
    let log = thread::spawn(move || {
        let mut lines = Vec::new();
        let mut r = BufReader::new(b.try_clone().unwrap());
        let mut w = b;
        loop {
            let mut buf = String::new();
            match r.read_line(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    lines.push(buf.trim_end().to_string());
                    let reply = if buf.starts_with("GET debconf/priority") {
                        "0 high\n"
                    } else {
                        "0 ok\n"
                    };
                    if w.write_all(reply.as_bytes()).is_err() {
                        break;
                    }
                }
            }
        }
        lines
    });
    let mut child = Command::new(bin())
        .args(args)
        .env("DEBIAN_HAS_FRONTEND", "1")
        .env("LC_ALL", "C")
        .env_remove("DEBCONF_REDIR")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(
            a.try_clone().unwrap(),
        )))
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(a)))
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Bound the wait so a wedged protocol can't hang the suite.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(s) => break s,
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                panic!("debconf-apt-progress did not exit");
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    };
    let lines = log.join().unwrap_or_default();
    (status.code().unwrap_or(-1), lines)
}

#[test]
fn start_bar_protocol_and_stop() {
    let (rc, lines) = run_with_frontend(&["--start"]);
    assert_eq!(rc, 0);
    assert!(lines.contains(&"PROGRESS START 0 100 debconf-apt-progress/title".to_string()));
    // --start emits START+INFO and returns; no STOP (that is --stop's job).
    assert_eq!(
        lines.last().map(String::as_str),
        Some("PROGRESS INFO debconf-apt-progress/preparing")
    );
}

#[test]
fn stop_bar_sends_progress_stop_only_with_frontend() {
    // had_frontend=1 (DEBIAN_HAS_FRONTEND set) -> ConfModule::stop() is
    // skipped; only the PROGRESS STOP command goes out.
    let (rc, lines) = run_with_frontend(&["--stop"]);
    assert_eq!(rc, 0);
    assert_eq!(lines, vec!["PROGRESS STOP".to_string()]);
}

#[test]
fn run_progress_end_to_end() {
    // /bin/true ignores the status fd and exits 0 immediately.
    let (rc, lines) = run_with_frontend(&["/bin/true"]);
    assert_eq!(rc, 0);
    assert!(lines.contains(&"PROGRESS START 0 100 debconf-apt-progress/title".to_string()));
    assert!(lines.contains(&"PROGRESS INFO debconf-apt-progress/preparing".to_string()));
    assert!(lines.contains(&"GET debconf/priority".to_string()));
    // had_frontend=1 -> ConfModule::stop() is skipped; PROGRESS STOP only.
    assert_eq!(lines.last().map(String::as_str), Some("PROGRESS STOP"));
}

#[test]
fn child_exit_status_propagates() {
    let (rc, _) = run_with_frontend(&["/bin/false"]);
    assert_eq!(rc, 1);
}
