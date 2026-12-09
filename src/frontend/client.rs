// SPDX-License-Identifier: GPL-3.0-or-later
//! `Debconf::Client::ConfModule` — the confmodule *client* side of the
//! debconf wire protocol. Commands are printed to stdout (or fd 3 when
//! `DEBCONF_REDIR` is set) and replies are read from stdin.

use std::fs::File;
use std::io::{self, BufRead, Write};

use super::perl_warn_uninit;

/// A protocol reply: `(code, text)` where each side may be undef.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// `$ret[0]` — the numeric return code (e.g. `"0"`, `"30"`).
    pub code: Option<Vec<u8>>,
    /// `$ret[1]` — the textual return code.
    pub text: Option<Vec<u8>>,
}

impl Reply {
    /// perl `$ret[0] eq '30'` style comparisons done by callers emit
    /// their own warnings; helpers here just expose the raw fields.
    pub fn code_is(&self, s: &str) -> bool {
        self.code.as_deref() == Some(s.as_bytes())
    }
}

/// perl `print` to a socket/pipe whose read end was closed kills the
/// process with SIGPIPE. Rust ignores SIGPIPE, so emulate the exit
/// status (128+13) on EPIPE.
pub fn write_or_sigpipe(w: &mut dyn Write, buf: &[u8]) -> io::Result<()> {
    match w.write_all(buf) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => std::process::exit(141),
        r => r,
    }
}

/// The client module state: output handle selection (`DEBCONF_REDIR`)
/// plus the shared `<STDIN>` line counter for warning locations.
pub struct Client {
    /// When `DEBCONF_REDIR` is set, commands go to a dup of fd 3
    /// (perl reopens `STDOUT` onto it at `import` time).
    redir: Option<File>,
    stdin_lines: u64,
}

impl Client {
    pub fn new() -> Self {
        // perl: `exists $ENV{DEBCONF_REDIR} && $ENV{DEBCONF_REDIR}`
        let redir = std::env::var("DEBCONF_REDIR")
            .ok()
            .filter(|v| !v.is_empty() && v != "0");
        let redir = redir.and_then(|_| {
            // `open(STDOUT, ">&", 3)` — write to whatever fd 3 is.
            // `/proc/self/fd/3` covers pipes/files; sockets can't be
            // reopened that way, so fall back to /dev/fd then /dev/null
            // (perl's failed open leaves STDOUT unusable — writes drop).
            for p in ["/proc/self/fd/3", "/dev/fd/3"] {
                if let Ok(f) = File::options().write(true).open(p) {
                    return Some(f);
                }
            }
            File::options().write(true).open("/dev/null").ok()
        });
        Self {
            redir,
            stdin_lines: 0,
        }
    }

    /// Send one protocol command and read its reply.
    ///
    /// `parts` are the command words (`["PROGRESS","SET","42"]`); `None`
    /// entries model perl `undef` arguments (they warn in `join`).
    pub fn call(&mut self, parts: &[Option<&[u8]>]) -> Reply {
        // `my $c=join (' ', $command, @_)` — Client/ConfModule.pm:122
        let mut c: Vec<u8> = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                c.push(b' ');
            }
            match p {
                Some(w) => c.extend_from_slice(w),
                None => {
                    perl_warn_uninit("in join or string", "Client/ConfModule.pm", 122);
                }
            }
        }
        c.push(b'\n');

        // Newline check on the joined command — module lines 125-126.
        if c[..c.len() - 1].contains(&b'\n') {
            eprintln!("Warning: Newline present in parameters passed to debconf.");
            eprintln!("This will probably cause strange things to happen!");
        }

        // `print "$c\n"` — unchecked in perl; EPIPE kills via SIGPIPE.
        {
            let mut out = self.out();
            let _ = write_or_sigpipe(&mut out, &c);
            let _ = out.flush();
        }

        // `my $ret=<STDIN>` — byte-oriented; perl `$/` is "\n".
        let line = match self.read_stdin_line() {
            None => {
                // $ret = undef — chomp/split/eq all warn (lines 133-135).
                perl_warn_uninit("$ret in scalar chomp", "Client/ConfModule.pm", 133);
                perl_warn_uninit("$ret in split", "Client/ConfModule.pm", 134);
                perl_warn_uninit("$ret[0] in string eq", "Client/ConfModule.pm", 135);
                return Reply {
                    code: None,
                    text: None,
                };
            }
            Some(mut buf) => {
                // chomp: strip exactly one trailing "\n".
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                }
                buf
            }
        };

        // `split(/\s/, $ret, 2)` — splits on the FIRST whitespace byte;
        // the remainder is kept whole (leading ws yields an empty
        // first field, a trailing ws yields an empty second field).
        let (first, second) = split_ws2(&line);
        let mut ret: Vec<Option<Vec<u8>>> = Vec::new();
        ret.push(first);
        if let Some(s) = second {
            ret.push(Some(s));
        }

        // `if ($ret[0] eq '1')` — escaped data. An empty reply leaves
        // `$ret[0]` undef and the `eq` warns (line 135).
        let first_is_one = match ret.first() {
            Some(Some(v)) => v == b"1",
            _ => {
                perl_warn_uninit("$ret[0] in string eq", "Client/ConfModule.pm", 135);
                false
            }
        };
        if first_is_one {
            // `split /(\\.)/, $ret[1]` + `s/\\(.)/.../eg`
            let src = ret.get(1).cloned().unwrap_or(None);
            let unescaped = match src {
                Some(v) => Some(unescape(&v)),
                None => {
                    perl_warn_uninit("$ret[1] in split", "Client/ConfModule.pm", 139);
                    Some(Vec::new())
                }
            };
            ret[0] = Some(b"0".to_vec());
            if ret.len() < 2 {
                ret.push(None);
            }
            ret[1] = unescaped;
        }

        Reply {
            code: ret.first().cloned().unwrap_or(None),
            text: ret.get(1).cloned().unwrap_or(None),
        }
    }

    /// Scalar-context call — returns the textual reply (`$ret[1]`).
    pub fn scalar(&mut self, parts: &[Option<&[u8]>]) -> Option<Vec<u8>> {
        self.call(parts).text
    }

    /// Read one `<STDIN>` record (through the first `\n`). Returns the
    /// raw bytes including the newline, `None` on EOF/error (perl
    /// `$ret = undef`). Shares the `$.` counter with all stdin reads.
    pub fn read_stdin_line(&mut self) -> Option<Vec<u8>> {
        let mut buf = Vec::new();
        let stdin = io::stdin();
        let mut lock = stdin.lock();
        match lock.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                self.stdin_lines += 1;
                super::set_input_line(self.stdin_lines);
                Some(buf)
            }
        }
    }

    /// `stop` — prints `STOP` and never reads a reply.
    pub fn stop(&mut self) {
        let mut out = self.out();
        let _ = write_or_sigpipe(&mut out, b"STOP\n");
        let _ = out.flush();
    }

    /// `print` to the (possibly `DEBCONF_REDIR`-rebinding) STDOUT —
    /// used by the passthrough command channel in debconf-apt-progress.
    pub fn write_raw(&mut self, buf: &[u8]) -> io::Result<()> {
        let mut out = self.out();
        write_or_sigpipe(&mut out, buf)?;
        out.flush()
    }

    fn out(&mut self) -> Box<dyn Write + '_> {
        match &mut self.redir {
            Some(f) => Box::new(f),
            None => Box::new(io::stdout().lock()),
        }
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

/// perl `split(/\s/, $s, 2)`.
fn split_ws2(s: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    if s.is_empty() {
        return (None, None);
    }
    let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    match s.iter().position(|&b| is_ws(b)) {
        None => (Some(s.to_vec()), None),
        Some(0) => {
            // Leading whitespace: first field is "".
            (Some(Vec::new()), Some(s[1..].to_vec()))
        }
        Some(i) => (Some(s[..i].to_vec()), Some(s[i + 1..].to_vec())),
    }
}

/// The `s/\\(.)/$1 eq "n" ? "\n" : $1/eg` unescaping of reply text.
fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            let c = s[i + 1];
            out.push(if c == b'n' { b'\n' } else { c });
            i += 2;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}
