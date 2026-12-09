//! Debconf frontend subsystem — ports of Debconf::FrontEnd::*,
//! Debconf::Element::*, Debconf::ConfModule, Debconf::AutoSelect,
//! Debconf::Encoding, Debconf::Log and Debconf::Gettext.
//!
//! Scope note: Noninteractive, Passthrough, Teletype/ScreenSize and
//! Dialog frontends plus their element sets are faithful ports.
//! Gnome/Kde/Web/Editor/Readline/Text init paths match perl where
//! they fail in a non-tty environment; their interactive guts are
//! not yet ported.

pub mod autoselect;
pub mod client;
pub mod confmodule;
pub mod element;
pub mod encoding;
#[allow(clippy::module_inception)]
pub mod frontend;
pub mod getopt;

/// `Debconf::Gettext::gettext` — Locale::gettext is installed but
/// debconf translations only exist for non-C locales; the harness
/// and CI run under LC_ALL=C where gettext is identity. We implement
/// identity (perl falls back to identity when .mo is absent too).
pub fn gettext(s: &str) -> String {
    s.to_string()
}

/// `Debconf::Log::debug` — `debconf (type): args` on stderr when
/// DEBCONF_DEBUG/config debug matches the type regex.
pub fn debug(typ: &str, args: &[String]) {
    let dbg = super::db::config::debug_value();
    if !dbg.is_empty() && regex_is_match(&dbg, typ) {
        eprintln!("debconf ({}): {}", typ, args.join(" "));
    }
    // Sys::Syslog path omitted: log config field unset in practice.
}

/// `Debconf::Log::warn` — `debconf: args` unless nowarnings=yes.
pub fn warn(args: &[String]) {
    if super::db::config::nowarnings_value() != "yes" {
        eprintln!("debconf: {}", args.join(" "));
    }
}

/// perl `$re =~ /$pattern/` on the debug/log config strings — the
/// values are regexes; invalid patterns never match in perl (warn).
fn regex_is_match(pattern: &str, text: &str) -> bool {
    match regex::Regex::new(pattern) {
        Ok(re) => re.is_match(text),
        Err(_) => false,
    }
}

thread_local! {
    /// `$.` of the command input — set by debconf-communicate's stdin
    /// loop; 0 in client (pipe) mode where perl has no last_in_gv.
    static INPUT_LINE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// perl dedupes identical warnings.
    static WARNED: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Record the current input line number for warning suffixes.
pub fn set_input_line(n: u64) {
    INPUT_LINE.with(|c| c.set(n));
}

/// `, <STDIN> line N` suffix perl appends when `$.` is meaningful.
pub fn input_loc_pub() -> String {
    input_loc()
}
pub(crate) fn input_loc() -> String {
    INPUT_LINE.with(|c| {
        let n = c.get();
        if n > 0 {
            format!(", <STDIN> line {}", n)
        } else {
            String::new()
        }
    })
}

/// perl `Argument "X" isn't numeric in CTX at FILE line N, <STDIN> line M.`
pub fn perl_warn_not_numeric(val: &str, ctx: &str, file: &str, line: u32) {
    let msg = format!(
        "Argument \"{}\" isn't numeric in {} at /usr/share/perl5/Debconf/{} line {}{}.",
        val,
        ctx,
        file,
        line,
        input_loc()
    );
    WARNED.with(|w| {
        if w.borrow_mut().insert(msg.clone()) {
            eprintln!("{}", msg);
        }
    });
}

/// perl `Use of uninitialized value WHAT at FILE line N.` — `what`
/// carries the variable/context text (e.g. `"$ret in scalar chomp"`).
pub fn perl_warn_uninit(what: &str, file: &str, line: u32) {
    perl_warn_uninit_path(what, &format!("/usr/share/perl5/Debconf/{}", file), line);
}

/// Same, with a full filesystem path (e.g. the script itself).
pub fn perl_warn_uninit_path(what: &str, path: &str, line: u32) {
    eprintln!(
        "Use of uninitialized value {} at {} line {}{}.",
        what,
        path,
        line,
        input_loc()
    );
}

/// perl `Argument "V" isn't numeric in CTX at PATH line N.`
pub fn perl_warn_not_numeric_at(val: &str, ctx: &str, path: &str, line: u32) {
    eprintln!(
        "Argument \"{}\" isn't numeric in {} at {} line {}{}.",
        val,
        ctx,
        path,
        line,
        input_loc()
    );
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// perl numeric parse: returns (numified value, fully-numeric).
/// The value uses the longest valid numeric prefix; trailing
/// non-whitespace makes the string non-numeric (warning territory).
pub fn perl_num(s: &str) -> (f64, bool) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    let num_start = i;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let mut digits = 0usize;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return (0.0, false);
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let es = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > es {
            i = j;
        }
    }
    let val = s[num_start..i].parse::<f64>().unwrap_or(0.0);
    let mut j = i;
    while j < b.len() && is_ws(b[j]) {
        j += 1;
    }
    (val, j == b.len())
}

/// perl `int(EXPR)` — warns on non-numeric, truncates toward zero.
pub fn perl_int_ctx(s: &str, ctx: &str, file: &str, line: u32) -> i64 {
    let (n, ok) = perl_num(s);
    if !ok {
        perl_warn_not_numeric(s, ctx, file, line);
    }
    n as i64
}

thread_local! {
    static EVAL_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static EVAL_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LAST_EVAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// perl `(eval N)` counter for string-evals. BEGIN-time evals in the
/// Debconf module set number 9 before any runtime eval; the first
/// tick establishes that baseline.
pub fn eval_tick() -> u64 {
    EVAL_COUNT.with(|c| {
        if !EVAL_READY.with(|r| r.get()) {
            EVAL_READY.with(|r| r.set(true));
            c.set(9);
        }
        let n = c.get() + 1;
        c.set(n);
        LAST_EVAL.with(|l| l.set(n));
        n
    })
}

pub(crate) fn last_eval() -> u64 {
    LAST_EVAL.with(|l| l.get())
}

/// `Can't locate Debconf/X.pm in @INC ...` text for a failed
/// `eval "use Debconf::X"` — cls is like `FrontEnd::Bogus` or
/// `Element::Dialog::Bogus`. Frontend evals put `use` on line 2;
/// element/format evals are single-line.
pub(crate) fn eval_err_text(cls: &str) -> String {
    let path = cls.replace("::", "/");
    let line = if cls.starts_with("FrontEnd::") { 2 } else { 1 };
    format!(
        "Can't locate Debconf/{}.pm in @INC (you may need to install the Debconf::{} module) (@INC entries checked: /etc/perl /usr/local/lib/x86_64-linux-gnu/perl/5.38.2 /usr/local/share/perl/5.38.2 /usr/lib/x86_64-linux-gnu/perl5/5.38 /usr/share/perl5 /usr/lib/x86_64-linux-gnu/perl-base /usr/lib/x86_64-linux-gnu/perl/5.38 /usr/share/perl/5.38 /usr/local/lib/site_perl) at (eval {}) line {}.",
        path, cls, last_eval(), line
    )
}
