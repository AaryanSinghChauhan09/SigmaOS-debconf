// SPDX-License-Identifier: GPL-3.0-or-later
//! `debconf-apt-progress` — runs a command (typically apt) under a
//! passthrough debconf frontend, translating its status-fd lines into
//! debconf progress commands and proxying its debconf traffic.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

use rustix::event::{PollFd, PollFlags};
use rustix::io::Errno;

use sigmaos_debconf::frontend::client::{Client, Reply};
use sigmaos_debconf::frontend::{perl_warn_not_numeric_at, perl_warn_uninit_path};

const SCRIPT: &str = "/usr/bin/debconf-apt-progress";

fn prog0() -> String {
    std::env::args_os()
        .next()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn env_set(name: &str, val: &OsString) {
    std::env::set_var(name, val);
}
fn env_set_s(name: &str, val: &str) {
    std::env::set_var(name, val);
}
fn env_remove(name: &str) {
    std::env::remove_var(name);
}
/// perl `exists $ENV{N} && $ENV{N} ne ''`
fn envnonempty(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}
/// perl truthiness of `$ENV{N}` (unset/""/"0" are false)
fn env_truthy(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// `$!`-style errno text (strerror without the "(os error N)" suffix).
fn errno_str(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => errno_text(n),
        None => e.to_string(),
    }
}
fn errno_num(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(0)
}

/// perl `die` — a message without a trailing newline gets
/// " at FILE line N." appended; the exit status is `$!` (errno) when
/// nonzero, else 255.
fn perl_die(msg: &str, line: u32, errno: i32) -> ! {
    let mut m = msg.to_string();
    if !m.ends_with('\n') {
        m.push_str(&format!(" at {} line {}.\n", SCRIPT, line));
    }
    eprint!("{}", m);
    std::process::exit(if errno != 0 { errno } else { 255 });
}

/// `$!` text without the "(os error N)" suffix.
fn errno_text(errno: i32) -> String {
    let s = io::Error::from_raw_os_error(errno).to_string();
    match s.strip_suffix(&format!(" (os error {})", errno)) {
        Some(t) => t.to_string(),
        None => s,
    }
}

// ---------- fd helpers ----------

/// `checkdup2(old,new)` — place a dup of `src` at fd number `target`
/// when free (F_DUPFD with min=target lands exactly on `target`), else
/// the lowest free fd above it. Callers use the actual number.
fn place_fd(src: &impl AsFd, target: i32) -> OwnedFd {
    let fd = rustix::io::fcntl_dupfd_cloexec(src, target).unwrap_or_else(|e| {
        perl_die(
            &format!(
                "{}: can't dup fd {} to {}: {}\n",
                prog0(),
                src.as_fd().as_raw_fd(),
                target,
                errno_str(&io::Error::from_raw_os_error(e.raw_os_error()))
            ),
            43,
            e.raw_os_error(),
        )
    });
    // F_DUPFD_CLOEXEC sets CLOEXEC; perl's dup2 target does not.
    if let Ok(flags) = rustix::io::fcntl_getfd(&fd) {
        let _ = rustix::io::fcntl_setfd(&fd, flags & !rustix::io::FdFlags::CLOEXEC);
    }
    fd
}

fn nocloexec(fd: &impl AsFd) {
    if let Ok(flags) = rustix::io::fcntl_getfd(fd) {
        let _ = rustix::io::fcntl_setfd(fd, flags & !rustix::io::FdFlags::CLOEXEC);
    }
}

fn nonblock(fd: &impl AsFd) {
    if let Ok(flags) = rustix::fs::fcntl_getfl(fd) {
        let _ = rustix::fs::fcntl_setfl(fd, flags | rustix::fs::OFlags::NONBLOCK);
    }
}

// ---------- Getopt::Long (default config) ----------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Flag,
    Str,
    Int,
}

struct Spec {
    name: &'static str,
    kind: Kind,
    negatable: bool,
}

const SPECS: &[Spec] = &[
    Spec {
        name: "config",
        kind: Kind::Flag,
        negatable: false,
    },
    Spec {
        name: "start",
        kind: Kind::Flag,
        negatable: false,
    },
    Spec {
        name: "from",
        kind: Kind::Int,
        negatable: false,
    },
    Spec {
        name: "to",
        kind: Kind::Int,
        negatable: false,
    },
    Spec {
        name: "stop",
        kind: Kind::Flag,
        negatable: false,
    },
    Spec {
        name: "logfile",
        kind: Kind::Str,
        negatable: false,
    },
    Spec {
        name: "logstderr",
        kind: Kind::Flag,
        negatable: false,
    },
    Spec {
        name: "progress",
        kind: Kind::Flag,
        negatable: true,
    },
    Spec {
        name: "dlwaypoint",
        kind: Kind::Int,
        negatable: false,
    },
];

#[derive(Default)]
struct Opts {
    config: bool,
    start: bool,
    from: Option<f64>,
    to: Option<f64>,
    stop: bool,
    logfile: Option<Vec<u8>>,
    logstderr: bool,
    progress: bool,
    dlwaypoint: f64,
}

fn is_int_val(v: &[u8]) -> bool {
    let s = std::str::from_utf8(v).unwrap_or("");
    let t = s.strip_prefix(['+', '-']).unwrap_or(s);
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
}

/// Getopt::Long default config: ignorecase + auto_abbrev, no bundling,
/// permute, `--` ends options. Errors print to stderr but parsing
/// continues; unrecognized arguments stay in the positional list.
fn parse_opts(args: &[OsString]) -> (Opts, Vec<OsString>) {
    let mut o = Opts {
        progress: true,
        dlwaypoint: 15.0,
        ..Default::default()
    };
    let mut pos: Vec<OsString> = Vec::new();
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let arg = &args[i];
        let bytes = arg.as_os_str().as_bytes();
        if end_opts || bytes.len() < 2 || bytes[0] != b'-' || bytes == b"-" {
            pos.push(arg.clone());
            i += 1;
            continue;
        }
        if bytes == b"--" {
            end_opts = true;
            i += 1;
            continue;
        }
        let body = if bytes[1] == b'-' {
            &bytes[2..]
        } else {
            &bytes[1..]
        };
        let (name, inline_val) = match body.iter().position(|&b| b == b'=') {
            Some(p) => (&body[..p], Some(body[p + 1..].to_vec())),
            None => (body, None),
        };
        let name_l = String::from_utf8_lossy(name).to_lowercase();

        // Exact match first (including "no-" forms of negatable specs).
        let mut found: Option<(&Spec, bool)> = None;
        for spec in SPECS {
            if spec.name.as_bytes().eq_ignore_ascii_case(name) {
                found = Some((spec, false));
                break;
            }
            if spec.negatable {
                let neg = format!("no-{}", spec.name);
                if neg.as_bytes().eq_ignore_ascii_case(name) {
                    found = Some((spec, true));
                    break;
                }
            }
        }
        if found.is_none() {
            // Unique case-insensitive prefix among all candidate names.
            let mut cands: Vec<(&Spec, bool)> = Vec::new();
            for spec in SPECS {
                if spec.name.len() >= name_l.len()
                    && spec.name.to_lowercase().starts_with(name_l.as_str())
                {
                    cands.push((spec, false));
                }
                if spec.negatable {
                    let neg = format!("no-{}", spec.name);
                    if neg.len() >= name_l.len() && neg.starts_with(name_l.as_str()) {
                        cands.push((spec, true));
                    }
                }
            }
            match cands.len() {
                0 => {
                    eprintln!("Unknown option: {}", String::from_utf8_lossy(name));
                    pos.push(arg.clone());
                    i += 1;
                    continue;
                }
                1 => found = Some(cands[0]),
                _ => {
                    let list = cands
                        .iter()
                        .map(|(s, n)| {
                            if *n {
                                format!("no-{}", s.name)
                            } else {
                                s.name.to_string()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    eprintln!(
                        "Option {} is ambiguous ({})",
                        String::from_utf8_lossy(name),
                        list
                    );
                    pos.push(arg.clone());
                    i += 1;
                    continue;
                }
            }
        }
        let (spec, negate) = found.unwrap();

        // Resolve the value.
        let mut consumed = 1usize;
        let value: Option<Vec<u8>> = if spec.kind == Kind::Flag {
            if inline_val.is_some() {
                eprintln!(
                    "Option {} does not take an argument",
                    String::from_utf8_lossy(name)
                );
                pos.push(arg.clone());
                i += 1;
                continue;
            }
            None
        } else {
            match inline_val {
                Some(v) => {
                    if v.is_empty() {
                        eprintln!(
                            "Option {} requires an argument",
                            String::from_utf8_lossy(name)
                        );
                        pos.push(arg.clone());
                        i += 1;
                        continue;
                    }
                    Some(v)
                }
                None => {
                    if i + 1 >= args.len() {
                        eprintln!(
                            "Option {} requires an argument",
                            String::from_utf8_lossy(name)
                        );
                        pos.push(arg.clone());
                        i += 1;
                        continue;
                    }
                    consumed = 2;
                    Some(args[i + 1].as_os_str().as_bytes().to_vec())
                }
            }
        };

        if spec.kind == Kind::Int {
            let v = value.clone().unwrap_or_default();
            if !is_int_val(&v) {
                eprintln!(
                    "Value \"{}\" invalid for option {} (number expected)",
                    String::from_utf8_lossy(&v),
                    String::from_utf8_lossy(name)
                );
                pos.push(arg.clone());
                if consumed == 2 {
                    pos.push(args[i + 1].clone());
                }
                i += consumed;
                continue;
            }
        }

        match (spec.name, negate) {
            ("config", _) => o.config = true,
            ("start", _) => o.start = true,
            ("from", _) => {
                o.from = value.map(|v| String::from_utf8_lossy(&v).parse::<f64>().unwrap_or(0.0))
            }
            ("to", _) => {
                o.to = value.map(|v| String::from_utf8_lossy(&v).parse::<f64>().unwrap_or(0.0))
            }
            ("stop", _) => o.stop = true,
            ("logfile", _) => o.logfile = value,
            ("logstderr", _) => o.logstderr = true,
            ("progress", n) => o.progress = !n,
            ("dlwaypoint", _) => {
                o.dlwaypoint = value
                    .map(|v| String::from_utf8_lossy(&v).parse::<f64>().unwrap_or(0.0))
                    .unwrap_or(0.0)
            }
            _ => {}
        }
        i += consumed;
    }
    (o, pos)
}

// ---------- ConfModule client wrappers ----------

fn cm_call(client: &mut Client, cmd: &str, args: &[Option<&[u8]>]) -> Reply {
    let mut parts: Vec<Option<&[u8]>> = vec![Some(cmd.as_bytes())];
    parts.extend_from_slice(args);
    client.call(&parts)
}

fn cm_scalar(client: &mut Client, cmd: &str, args: &[Option<&[u8]>]) -> Option<Vec<u8>> {
    let mut parts: Vec<Option<&[u8]>> = vec![Some(cmd.as_bytes())];
    parts.extend_from_slice(args);
    client.scalar(&parts)
}

/// perl `if ($ret[0] eq '30')` — warns on undef at the script line.
fn ret30(r: &Reply, line: u32) -> bool {
    match &r.code {
        Some(c) => c == b"30",
        None => {
            perl_warn_uninit_path("$ret[0] in string eq", SCRIPT, line);
            false
        }
    }
}

// ---------- the script ----------

struct Ctx {
    client: Client,
    progress: bool,
    dlwaypoint: f64,
    had_frontend: bool,
    pid: Option<Child>,
    cancelled: u32,
    cancel_sent_signal: u32,
}

impl Ctx {
    fn cancel(&mut self) {
        self.cancelled += 1;
        if let Some(pid) = self.pid.as_ref() {
            self.cancel_sent_signal += 1;
            let sig = if self.cancel_sent_signal == 1 {
                rustix::process::Signal::INT
            } else {
                rustix::process::Signal::KILL
            };
            if let Some(p) = rustix::process::Pid::from_raw(pid.id() as i32) {
                let _ = rustix::process::kill_process(p, sig);
            }
        }
    }

    fn progress_call(&mut self, args: &[Option<&[u8]>]) -> Reply {
        cm_call(&mut self.client, "PROGRESS", args)
    }

    fn start_bar(&mut self, from: f64, to: f64) {
        if self.progress {
            self.progress_call(&[
                Some(b"START"),
                Some(num_str(from).as_bytes()),
                Some(num_str(to).as_bytes()),
                Some(b"debconf-apt-progress/title"),
            ]);
            let r = self.progress_call(&[Some(b"INFO"), Some(b"debconf-apt-progress/preparing")]);
            if ret30(&r, 393) {
                self.cancel();
            }
        }
    }

    fn stop_bar(&mut self) {
        if self.progress {
            self.progress_call(&[Some(b"STOP")]);
        }
        if !self.had_frontend {
            self.client.stop();
        }
    }
}

/// perl number→string for the integral values used here.
fn num_str(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{}", v)
    }
}

/// perl `split /:/, $line, 4` — at most 4 fields, 4th keeps colons;
/// trailing missing fields are undef; a line with fewer than 3 colons
/// leaves later fields undef; empty line yields no fields.
fn split_colon4(line: &[u8]) -> [Option<&[u8]>; 4] {
    let mut out: [Option<&[u8]>; 4] = [None; 4];
    if line.is_empty() {
        return out;
    }
    let mut rest = line;
    for slot in out.iter_mut().take(3) {
        match rest.iter().position(|&b| b == b':') {
            Some(p) => {
                *slot = Some(&rest[..p]);
                rest = &rest[p + 1..];
            }
            None => {
                *slot = Some(rest);
                return out;
            }
        }
    }
    out[3] = Some(rest);
    out
}

fn perl_num(b: &[u8]) -> (f64, bool) {
    sigmaos_debconf::frontend::perl_num(&String::from_utf8_lossy(b))
}

fn handle_status(ctx: &mut Ctx, from: f64, to: f64, line: &[u8], command_write: &mut UnixStream) {
    let f = split_colon4(line);
    let status = f[0];
    let _pkg = f[1];
    let percent = f[2];
    let description = f[3];

    let s = status.unwrap_or(b"");
    let (min, len): (f64, f64);
    // `$status eq '...'` — undef warns at each comparison line.
    let is = |want: &[u8], lineno: u32| -> bool {
        if status.is_none() {
            perl_warn_uninit_path("$status in string eq", SCRIPT, lineno);
        }
        s == want
    };
    if is(b"dlstatus", 152) {
        min = 0.0;
        len = ctx.dlwaypoint;
    } else if is(b"pmstatus", 156) {
        min = ctx.dlwaypoint;
        len = 100.0 - ctx.dlwaypoint;
    } else if is(b"media-change", 160) {
        cm_call(
            &mut ctx.client,
            "SUBST",
            &[
                Some(b"debconf-apt-progress/media-change"),
                Some(b"MESSAGE"),
                description,
            ],
        );
        let r = cm_call(
            &mut ctx.client,
            "INPUT",
            &[
                Some(b"critical"),
                Some(b"debconf-apt-progress/media-change"),
            ],
        );
        // `$ret[0] == 0` — numeric eq.
        let ok = match &r.code {
            Some(c) => perl_num(c).0 == 0.0,
            None => {
                perl_warn_uninit_path("$ret[0] in numeric eq (==)", SCRIPT, 166);
                false
            }
        };
        if !ok {
            perl_die("Can't display media change request!\n", 0, 0);
        }
        cm_call(&mut ctx.client, "GO", &[]);
        if let Err(e) = command_write.write_all(b"\n") {
            if e.kind() == io::ErrorKind::BrokenPipe {
                std::process::exit(141);
            }
            perl_die(
                &format!("can't talk to command fd: {}", errno_str(&e)),
                169,
                errno_num(&e),
            );
        }
        return;
    } else {
        return;
    }

    // Line 176: `$percent = ($percent * $len / 100 + $min)`
    // Line 177: `$percent = ($percent * ($to - $from) / 100 + $from)`
    // Line 178: `$percent =~ s/\..*//`
    let mut cur: Option<f64> = match percent {
        Some(p) => {
            let (v, numeric) = perl_num(p);
            if !numeric {
                perl_warn_not_numeric_at(
                    &String::from_utf8_lossy(p),
                    "multiplication (*)",
                    SCRIPT,
                    176,
                );
            }
            Some(v)
        }
        None => {
            perl_warn_uninit_path("$percent in multiplication (*)", SCRIPT, 176);
            None
        }
    };
    cur = match cur {
        Some(v) => Some(v * len / 100.0 + min),
        None => {
            perl_warn_uninit_path("$percent in multiplication (*)", SCRIPT, 176);
            perl_warn_uninit_path("$percent in division (/)", SCRIPT, 176);
            perl_warn_uninit_path("$percent in addition (+)", SCRIPT, 176);
            None
        }
    };
    cur = match cur {
        Some(v) => Some(v * (to - from) / 100.0 + from),
        None => {
            perl_warn_uninit_path("$percent in multiplication (*)", SCRIPT, 177);
            perl_warn_uninit_path("$percent in division (/)", SCRIPT, 177);
            perl_warn_uninit_path("$percent in addition (+)", SCRIPT, 177);
            None
        }
    };
    let pct_str = match cur {
        Some(v) => {
            let s = num_str(v);
            match s.find('.') {
                Some(p) => s[..p].to_string(),
                None => s,
            }
        }
        None => {
            perl_warn_uninit_path("$percent in substitution (s///)", SCRIPT, 178);
            String::new()
        }
    };

    if ctx.progress {
        let r = ctx.progress_call(&[Some(b"SET"), Some(pct_str.as_bytes())]);
        if ret30(&r, 181) {
            ctx.cancel();
        }
    }
    cm_call(
        &mut ctx.client,
        "SUBST",
        &[
            Some(b"debconf-apt-progress/info"),
            Some(b"DESCRIPTION"),
            description,
        ],
    );
    let r = ctx.progress_call(&[Some(b"INFO"), Some(b"debconf-apt-progress/info")]);
    if ret30(&r, 189) {
        ctx.cancel();
    }
}

fn handle_debconf_command(ctx: &mut Ctx, line: &[u8], reply_write: &mut UnixStream) {
    // `print "$line\n" || die "can't write to stdout: $!"` — STDOUT may
    // be rebound to fd 3 by DEBCONF_REDIR at `import` time.
    let mut out = Vec::with_capacity(line.len() + 1);
    out.extend_from_slice(line);
    out.push(b'\n');
    if let Err(e) = ctx.client.write_raw(&out) {
        perl_die(
            &format!("can't write to stdout: {}", errno_str(&e)),
            197,
            errno_num(&e),
        );
    }
    // `my $ret = <STDIN>; chomp $ret;`
    let raw = ctx.client.read_stdin_line();
    let ret_bytes = match raw {
        Some(mut b) => {
            if b.last() == Some(&b'\n') {
                b.pop();
            }
            b
        }
        None => {
            perl_warn_uninit_path("$ret in scalar chomp", SCRIPT, 199);
            perl_warn_uninit_path("$ret in concatenation (.) or string", SCRIPT, 200);
            Vec::new()
        }
    };
    // `print $debconf_reply_write "$ret\n" || die ...`
    let mut w = ret_bytes;
    w.push(b'\n');
    if let Err(e) = reply_write.write_all(&w) {
        if e.kind() == io::ErrorKind::BrokenPipe {
            std::process::exit(141);
        }
        perl_die(
            &format!("can't write to \\$debconf_reply_write: {}", errno_str(&e)),
            201,
            errno_num(&e),
        );
    }
}

/// Nonblocking drain into `buf`; `Ok(true)` on EOF.
fn drain(fd: &mut UnixStream, buf: &mut Vec<u8>) -> io::Result<bool> {
    let mut tmp = [0u8; 4096];
    loop {
        match fd.read(&mut tmp) {
            Ok(0) => {
                if !buf.is_empty() && buf.last() != Some(&b'\n') {
                    buf.push(b'\n');
                }
                return Ok(true);
            }
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.contains(&b'\n') {
                    return Ok(false);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn process_lines<F: FnMut(&[u8])>(buf: &mut Vec<u8>, mut f: F) {
    while let Some(p) = buf.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = buf.drain(..=p).collect();
        f(&line[..line.len() - 1]);
    }
}

fn run_progress(ctx: &mut Ctx, from: f64, to: f64, pos: &[OsString], opts: &Opts) -> i32 {
    if ctx.progress {
        let r = ctx.progress_call(&[Some(b"INFO"), Some(b"debconf-apt-progress/preparing")]);
        if ret30(&r, 219) {
            ctx.cancel();
            return 30;
        }
    }

    // Four pipes (perl `pipe`); socketpairs are equivalent here.
    let mkpair = |what: &str, line: u32| -> (UnixStream, UnixStream) {
        UnixStream::pair().unwrap_or_else(|e| {
            perl_die(
                &format!("{}: can't create {} pipe: {}", prog0(), what, errno_str(&e)),
                line,
                errno_num(&e),
            )
        })
    };
    let (mut status_read, status_write) = mkpair("status", 228);
    let (command_read, mut command_write) = mkpair("command", 236);
    let (mut dc_read, dc_write) = mkpair("debconf command", 241);
    let (dr_read, mut dr_write) = mkpair("debconf reply", 249);

    nonblock(&status_read);
    nonblock(&dc_read);

    // Child-side fds, preferring perl's fixed 4/5/6.
    let status_fd = place_fd(&status_write, 4);
    let dc_fd = place_fd(&dc_write, 6);
    let dr_fd = place_fd(&dr_read, 5);
    let status_num = status_fd.as_raw_fd();
    let dc_num = dc_fd.as_raw_fd();
    let dr_num = dr_fd.as_raw_fd();
    // perl `close`s the parent's copies post-fork; the placed fds keep
    // the descriptions alive until spawn, and the parent must not hold
    // the child's write ends open or EOF never arrives.
    drop(status_write);
    drop(dc_write);
    drop(dr_read);

    // apt_log: --logfile >>, --logstderr >&STDERR, else >/dev/null.
    let log_file: File = if let Some(p) = &opts.logfile {
        let path = OsString::from_vec(p.clone());
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .unwrap_or_else(|e| {
                perl_die(
                    &format!(
                        "{}: can't open {}: {}",
                        prog0(),
                        path.to_string_lossy(),
                        errno_str(&e)
                    ),
                    258,
                    errno_num(&e),
                )
            })
    } else if opts.logstderr {
        rustix::io::dup(std::io::stderr().as_fd())
            .map(File::from)
            .unwrap_or_else(|e| {
                perl_die(
                    &format!(
                        "{}: can't duplicate stderr: {}",
                        prog0(),
                        errno_str(&io::Error::from_raw_os_error(e.raw_os_error()))
                    ),
                    261,
                    e.raw_os_error(),
                )
            })
    } else {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open("/dev/null")
            .unwrap_or_else(|e| {
                perl_die(
                    &format!("{}: can't open /dev/null: {}", prog0(), errno_str(&e)),
                    264,
                    errno_num(&e),
                )
            })
    };
    nocloexec(&log_file);
    // Extra clones: one becomes child stderr, one stays for the
    // spawn-failure "can't exec" message (perl child's die output).
    let log_err = log_file.try_clone().unwrap_or_else(|e| {
        perl_die(
            &format!("can't duplicate stderr: {}", errno_str(&e)),
            0,
            errno_num(&e),
        )
    });
    let log_msg = log_file.try_clone().unwrap_or_else(|e| {
        perl_die(
            &format!("can't duplicate stderr: {}", errno_str(&e)),
            0,
            errno_num(&e),
        )
    });

    // passthrough(): `my $priority = ...::get('debconf/priority')` first.
    let priority = cm_scalar(&mut ctx.client, "GET", &[Some(b"debconf/priority")]);

    let cmd_os = pos
        .first()
        .map(|s| s.as_os_str())
        .unwrap_or_else(|| std::ffi::OsStr::new(""));
    let mut command = Command::new(cmd_os);
    command
        .arg("-o")
        .arg(format!("APT::Status-Fd={}", status_num))
        .arg("-o")
        .arg(format!("APT::Keep-Fds::={}", dr_num))
        .arg("-o")
        .arg(format!("APT::Keep-Fds::={}", dc_num))
        .args(&pos[1.min(pos.len())..])
        .env_remove("DEBIAN_HAS_FRONTEND")
        .env_remove("DEBCONF_REDIR")
        .env_remove("DEBCONF_SYSTEMRC")
        .env_remove("DEBCONF_PIPE")
        .env("DEBIAN_FRONTEND", "passthrough")
        .env("DEBCONF_READFD", dr_num.to_string())
        .env("DEBCONF_WRITEFD", dc_num.to_string())
        .env("APT_LISTCHANGES_FRONTEND", "none");
    match &priority {
        Some(p) => {
            command.env("DEBIAN_PRIORITY", OsString::from_vec(p.clone()));
        }
        None => {
            command.env_remove("DEBIAN_PRIORITY");
        }
    }
    if ctx.had_frontend {
        command
            .env("DEBCONF_DB_REPLACE", "configdb")
            .env("DEBCONF_DB_OVERRIDE", "Pipe{infd:none outfd:none}");
    }
    command
        .stdin(Stdio::from(OwnedFd::from(command_read)))
        .stdout(Stdio::from(OwnedFd::from(log_file)))
        .stderr(Stdio::from(OwnedFd::from(log_err)));

    let spawned = command.spawn();
    // Parent drops its copies of the child-side fds (perl closes them
    // post-fork); the Command (and its Stdio fds) drops here too.
    drop((status_fd, dc_fd, dr_fd));
    drop(command);

    let mut spawn_status: Option<i32> = None;
    match spawned {
        Ok(c) => ctx.pid = Some(c),
        Err(e) => {
            // perl child: `exec @_ or die "can't exec $_[0]: $!"` — the
            // die text lands on the child's stderr (= apt_log) with the
            // "at FILE line 137." suffix, and the child exits $!.
            let errno = e.raw_os_error().unwrap_or(1);
            spawn_status = Some(errno);
            let msg = format!(
                "can't exec {}: {} at {} line 137.\n",
                pos.first()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                errno_text(errno),
                SCRIPT
            );
            let mut m = log_msg;
            let _ = m.write_all(msg.as_bytes());
        }
    }

    // ---- select loop ----
    let mut status_eof = false;
    let mut dc_eof = false;
    let mut status_buf: Vec<u8> = Vec::new();
    let mut dc_buf: Vec<u8> = Vec::new();

    while !status_eof {
        let mut pfds: Vec<PollFd> = vec![PollFd::new(&status_read, PollFlags::IN)];
        if !dc_eof {
            pfds.push(PollFd::new(&dc_read, PollFlags::IN));
        }
        if let Err(e) = rustix::event::poll(&mut pfds, None) {
            if e == Errno::INTR {
                continue;
            }
            perl_die(
                &format!(
                    "{}: select failed: {}",
                    prog0(),
                    errno_str(&io::Error::from_raw_os_error(e.raw_os_error()))
                ),
                288,
                e.raw_os_error(),
            );
        }
        let s_ready = pfds.iter().any(|p| {
            p.as_fd().as_raw_fd() == status_read.as_raw_fd()
                && p.revents()
                    .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
        });
        let d_ready = pfds.iter().any(|p| {
            p.as_fd().as_raw_fd() == dc_read.as_raw_fd()
                && p.revents()
                    .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
        });
        drop(pfds);

        if s_ready {
            match drain(&mut status_read, &mut status_buf) {
                Ok(eof) => status_eof = eof,
                Err(e) => perl_die(
                    &format!("{}: read $status_read failed: {}", prog0(), errno_str(&e)),
                    299,
                    errno_num(&e),
                ),
            }
            process_lines(&mut status_buf, |l| {
                handle_status(ctx, from, to, l, &mut command_write)
            });
        }

        if !dc_eof && d_ready {
            match drain(&mut dc_read, &mut dc_buf) {
                Ok(eof) => dc_eof = eof,
                Err(e) => perl_die(
                    &format!(
                        "{}: read $debconf_command_read failed: {}",
                        prog0(),
                        errno_str(&e)
                    ),
                    329,
                    errno_num(&e),
                ),
            }
            process_lines(&mut dc_buf, |l| {
                handle_debconf_command(ctx, l, &mut dr_write)
            });
        }
    }

    // waitpid $pid,0; undef $pid; my $status = $?;
    let status: i32 = match spawn_status {
        Some(errno) => errno,
        None => {
            let st = ctx.pid.take().and_then(|mut c| c.wait().ok());
            match st {
                Some(es) => {
                    use std::os::unix::process::ExitStatusExt;
                    if es.signal().is_some() {
                        127
                    } else {
                        es.code().unwrap_or(0)
                    }
                }
                None => 0,
            }
        }
    };
    ctx.pid = None;

    if ctx.progress {
        let r = ctx.progress_call(&[Some(b"SET"), Some(num_str(to).as_bytes())]);
        if ret30(&r, 359) {
            ctx.cancel();
        }
    }

    status
}

fn main() {
    let argv: Vec<OsString> = std::env::args_os().skip(1).collect();

    // ---- env pre-processing (script top level) ----
    if envnonempty("DEBCONF_APT_PROGRESS_DB_REPLACE") {
        let v = std::env::var_os("DEBCONF_APT_PROGRESS_DB_REPLACE").unwrap();
        env_set("DEBCONF_DB_REPLACE", &v);
    } else {
        env_remove("DEBCONF_DB_REPLACE");
    }
    if envnonempty("DEBCONF_APT_PROGRESS_DB_OVERRIDE") {
        let v = std::env::var_os("DEBCONF_APT_PROGRESS_DB_OVERRIDE").unwrap();
        env_set("DEBCONF_DB_OVERRIDE", &v);
    } else {
        env_remove("DEBCONF_DB_OVERRIDE");
    }
    let had_frontend = std::env::var_os("DEBCONF_APT_PROGRESS_NO_FRONTEND").is_none();
    env_remove("DEBCONF_APT_PROGRESS_NO_FRONTEND");

    let saved_argv: Vec<OsString> = argv.clone();
    let (opts, pos) = parse_opts(&argv);

    if !opts.progress && (opts.start || opts.from.is_some() || opts.to.is_some() || opts.stop) {
        perl_die(
            "--no-progress cannot be used with --start, --from, --to, or --stop\n",
            0,
            0,
        );
    }
    if opts.from.is_some() != opts.to.is_some() {
        if opts.from.is_some() {
            perl_die(&format!("{}: --from requires --to\n", prog0()), 0, 0);
        }
        perl_die(&format!("{}: --to requires --from\n", prog0()), 0, 0);
    }
    let mut mutex = 0;
    if opts.config {
        mutex += 1;
    }
    if opts.start {
        mutex += 1;
    }
    if opts.stop {
        mutex += 1;
    }
    if mutex > 1 {
        perl_die(
            &format!(
                "{}: must use only one of --config, --start, or --stop\n",
                prog0()
            ),
            0,
            0,
        );
    }
    if (opts.config || opts.stop) && (opts.from.is_some() || opts.to.is_some()) {
        perl_die(
            &format!(
                "{}: cannot use --from or --to with --config or --stop\n",
                prog0()
            ),
            0,
            0,
        );
    }

    // start_debconf(@saved_argv) unless $config. Inside, when there is
    // no DEBIAN_HAS_FRONTEND, perl does `@ARGV = @_` — resurrecting the
    // full original argv (options included) for run_progress.
    let mut resurrected = false;
    if !opts.config && !env_truthy("DEBIAN_HAS_FRONTEND") {
        resurrected = true;
        if envnonempty("DEBCONF_DB_REPLACE") {
            let v = std::env::var_os("DEBCONF_DB_REPLACE").unwrap();
            env_set("DEBCONF_APT_PROGRESS_DB_REPLACE", &v);
        }
        if envnonempty("DEBCONF_DB_OVERRIDE") {
            let v = std::env::var_os("DEBCONF_DB_OVERRIDE").unwrap();
            env_set("DEBCONF_APT_PROGRESS_DB_OVERRIDE", &v);
        }
        env_set_s("DEBCONF_DB_REPLACE", "configdb");
        env_set_s("DEBCONF_DB_OVERRIDE", "Pipe{infd:none outfd:none}");
        env_set_s("DEBCONF_APT_PROGRESS_NO_FRONTEND", "1");
        // `import` sets PERL_DL_NONLAZY=1, then execs the frontend
        // wrapper; on failure perl continues as a plain client.
        env_set_s("PERL_DL_NONLAZY", "1");
        let prog = prog0();
        let frontend = if envnonempty("DEBCONF_USE_CDEBCONF") {
            "/usr/lib/cdebconf/debconf"
        } else {
            "/usr/share/debconf/frontend"
        };
        let _ = Command::new(frontend).arg(&prog).args(&saved_argv).exec();
    }

    let mut ctx = Ctx {
        client: Client::new(),
        progress: opts.progress,
        dlwaypoint: opts.dlwaypoint,
        had_frontend,
        pid: None,
        cancelled: 0,
        cancel_sent_signal: 0,
    };

    let eff_argv: &[OsString] = if resurrected { &saved_argv } else { &pos };

    let mut status: i32 = 0;

    if opts.config {
        print!(
            "DEBCONF_APT_PROGRESS_DB_REPLACE=\"$DEBCONF_DB_REPLACE\"\n\
             DEBCONF_APT_PROGRESS_DB_OVERRIDE=\"$DEBCONF_DB_OVERRIDE\"\n\
             export DEBCONF_APT_PROGRESS_DB_REPLACE DEBCONF_APT_PROGRESS_DB_OVERRIDE\n\
             DEBCONF_DB_REPLACE=configdb\n\
             DEBCONF_DB_OVERRIDE='Pipe{{infd:none outfd:none}}'\n\
             export DEBCONF_DB_REPLACE DEBCONF_DB_OVERRIDE\n"
        );
    } else if opts.start {
        ctx.start_bar(opts.from.unwrap_or(0.0), opts.to.unwrap_or(100.0));
    } else if let Some(from) = opts.from {
        status = run_progress(&mut ctx, from, opts.to.unwrap(), eff_argv, &opts);
    } else if opts.stop {
        ctx.stop_bar();
    } else {
        ctx.start_bar(0.0, 100.0);
        if ctx.cancelled == 0 {
            status = run_progress(&mut ctx, 0.0, 100.0, eff_argv, &opts);
            ctx.stop_bar();
        }
    }

    if ctx.cancelled > 0 {
        // `get("debconf/priority")` — result discarded.
        let _ = cm_scalar(&mut ctx.client, "GET", &[Some(b"debconf/priority")]);
        std::process::exit(30);
    } else if status == 30 {
        std::process::exit(3);
    } else {
        std::process::exit(status);
    }
}
