//! `Debconf::Encoding` + `Text::WrapI18N` — wrap/width/columns,
//! charmap-aware width and charset conversion.

use std::cell::Cell;

thread_local! {
    /// `$Debconf::Encoding::columns` (aliased to
    /// Text::WrapI18N's `$columns`).
    static COLUMNS: Cell<usize> = const { Cell::new(76) };
    /// `$Debconf::Encoding::charmap` — result of `locale charmap`.
    static CHARMAP: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub fn set_columns(n: usize) {
    COLUMNS.with(|c| c.set(n));
}

pub fn columns() -> usize {
    COLUMNS.with(|c| c.get())
}

/// `locale charmap` — cached. C/POSIX → ANSI_X3.4-1968, *.UTF-8 →
/// UTF-8, otherwise best-effort from LC_ALL/LANG.
pub fn charmap() -> String {
    if let Some(c) = CHARMAP.with(|c| c.borrow().clone()) {
        return c;
    }
    let loc = std::env::var("LC_ALL")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("LANG").ok().filter(|v| !v.is_empty()))
        .or_else(|| std::env::var("LC_CTYPE").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "C".to_string());
    let cm = if loc == "C" || loc == "POSIX" {
        "ANSI_X3.4-1968".to_string()
    } else if loc.to_ascii_lowercase().contains("utf-8")
        || loc.to_ascii_lowercase().contains("utf8")
    {
        "UTF-8".to_string()
    } else {
        loc
    };
    CHARMAP.with(|c| *c.borrow_mut() = Some(cm.clone()));
    cm
}

/// One decoded character + its display width + breakable flag,
/// mirroring Text::WrapI18N::_extract for a UTF-8 charmap.
#[allow(dead_code)]
struct Ch {
    /// byte length consumed (0 = invalid → '?' path handled by caller)
    len: usize,
    /// the character (as bytes for output)
    text: String,
    width: i32,
    brk: bool,
    is_lf: bool,
    is_nl: bool,
}

fn utf8_len(b: u8) -> usize {
    match b {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 0,
    }
}

/// Text::CharWidth::mblen for UTF-8 — validates continuation bytes.
fn mblen(s: &[u8]) -> isize {
    if s.is_empty() {
        return 0;
    }
    let l = utf8_len(s[0]);
    if l == 0 || s.len() < l {
        return -1;
    }
    for &b in &s[1..l] {
        if b & 0xc0 != 0x80 {
            return -1;
        }
    }
    // overlong / surrogate / >U+10FFFF checks (perl mblen is lax but
    // Text::CharWidth rejects clearly invalid sequences)
    l as isize
}

fn codepoint(s: &[u8]) -> u32 {
    match s.len() {
        1 => s[0] as u32,
        2 => (((s[0] & 0x1f) as u32) << 6) | (s[1] & 0x3f) as u32,
        3 => (((s[0] & 0x0f) as u32) << 12) | (((s[1] & 0x3f) as u32) << 6) | (s[2] & 0x3f) as u32,
        4 => {
            (((s[0] & 0x07) as u32) << 18)
                | (((s[1] & 0x3f) as u32) << 12)
                | (((s[2] & 0x3f) as u32) << 6)
                | (s[3] & 0x3f) as u32
        }
        _ => 0,
    }
}

/// Text::CharWidth::mbswidth for one character — wcwidth-ish.
fn char_width(cp: u32) -> i32 {
    if cp == 0x00ad {
        return 1;
    }
    // control characters → -1 (ignored by wrap)
    if (cp < 0x20) || (0x7f..0xa0).contains(&cp) {
        return -1;
    }
    // combining marks / zero-width
    if matches!(
        cp,
        0x0300..=0x036f
            | 0x0483..=0x0489
            | 0x0591..=0x05bd
            | 0x0610..=0x061a
            | 0x064b..=0x065f
            | 0x0670..=0x0670
            | 0x06d6..=0x06dc
            | 0x0e31..=0x0e3a
            | 0x0e47..=0x0e4e
            | 0x200b..=0x200f
            | 0x20d0..=0x20f0
            | 0xfe00..=0xfe0f
            | 0xfe20..=0xfe2f
    ) {
        return 0;
    }
    // wide / fullwidth
    if is_wide(cp) {
        return 2;
    }
    1
}

fn is_wide(cp: u32) -> bool {
    matches!(
        cp,
        0x1100..=0x115f
            | 0x2329..=0x232a
            | 0x2e80..=0x303e
            | 0x3041..=0x33ff
            | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xa000..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe52
            | 0xfe54..=0xfe66
            | 0xfe68..=0xfe6b
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1f64f
            | 0x1f900..=0x1f9ff
            | 0x20000..=0x2fffd
            | 0x30000..=0x3fffd
    )
}

/// Text::WrapI18N::_isCJ — CJK chars allow breaks without spaces.
fn is_cj(u: u32) -> bool {
    if (0x3000..=0x312f).contains(&u) {
        if matches!(
            u,
            0x300a | 0x300c | 0x300e | 0x3010 | 0x3014 | 0x3016 | 0x3018 | 0x301a
        ) {
            return false;
        }
        return true;
    }
    if (0x31a0..=0x31bf).contains(&u)
        || (0x31f0..=0x31ff).contains(&u)
        || (0x3400..=0x9fff).contains(&u)
        || (0xf900..=0xfaff).contains(&u)
        || (0x20000..=0x2ffff).contains(&u)
    {
        return true;
    }
    false
}

fn extract(s: &[u8]) -> (Ch, usize) {
    if s.is_empty() {
        return (
            Ch {
                len: 0,
                text: String::new(),
                width: 0,
                brk: false,
                is_lf: false,
                is_nl: false,
            },
            0,
        );
    }
    let l = mblen(s);
    if l == 0 || l == -1 {
        // invalid → '?' consuming one byte
        return (
            Ch {
                len: 1,
                text: "?".to_string(),
                width: 1,
                brk: false,
                is_lf: false,
                is_nl: false,
            },
            1,
        );
    }
    let l = l as usize;
    let bytes = &s[..l];
    let c = String::from_utf8_lossy(bytes).into_owned();
    let cp = codepoint(bytes);
    let w = char_width(cp);
    // breakable flag — UTF-8 charmap path
    let cm = charmap();
    let b = if cm.eq_ignore_ascii_case("utf-8") || cm.eq_ignore_ascii_case("utf8") {
        if l == 3 || l == 4 {
            is_cj(cp)
        } else {
            false
        }
    } else if cm.to_ascii_uppercase().starts_with("EUC")
        || cm.to_ascii_uppercase().starts_with("GB")
        || cm.to_ascii_uppercase().starts_with("BIG")
    {
        bytes[0] >= 0x80
    } else {
        false
    };
    let is_lf = bytes == b"\n";
    (
        Ch {
            len: l,
            text: c,
            width: w,
            brk: b,
            is_lf,
            is_nl: bytes == b"\n" || bytes == b"\r",
        },
        l,
    )
}

/// `Text::WrapI18N::wrap($top1, $top2, $text)` — $separator "\n",
/// $break '\s' unused (WrapI18N ignores it), huge/unexpand unsupported.
pub fn wrap(top1: &str, top2: &str, text: &str) -> String {
    let mut t: Vec<u8> = Vec::with_capacity(top1.len() + text.len());
    t.extend_from_slice(top1.as_bytes());
    t.extend_from_slice(text.as_bytes());
    // $text =~ s/\n+$/\n/
    while t.len() >= 2 && t[t.len() - 1] == b'\n' && t[t.len() - 2] == b'\n' {
        t.pop();
    }
    let cols = columns();
    let top2len = top2.len(); // perl length($top2) — bytes; callers pass ASCII
    let mut out = String::new();
    let mut len: i64 = 0;
    let mut word = String::new();
    let mut wlen: i64 = 0;
    let mut pos = 0usize;
    loop {
        if pos >= t.len() {
            return out + &word;
        }
        let (ch, used) = extract(&t[pos..]);
        pos += used;
        if ch.is_lf {
            out.push_str(&word);
            out.push('\n');
            if pos >= t.len() {
                return out;
            }
            len = 0;
            // $text = $top2 . $text — prepend top2 bytes
            let mut nt = Vec::with_capacity(top2len + (t.len() - pos));
            nt.extend_from_slice(top2.as_bytes());
            nt.extend_from_slice(&t[pos..]);
            t = nt;
            pos = 0;
            word.clear();
            wlen = 0;
            continue;
        } else if ch.width == -1 {
            continue;
        }
        let w = ch.width as i64;
        if len + wlen + w <= cols as i64 {
            if ch.text == " " || ch.brk {
                out.push_str(&word);
                out.push_str(&ch.text);
                len += wlen + w;
                word.clear();
                wlen = 0;
            } else {
                word.push_str(&ch.text);
                wlen += w;
            }
            continue;
        }
        // overflow
        if ch.text == " " {
            out.push_str(&word);
            out.push('\n');
            len = 0;
            let mut nt = Vec::with_capacity(top2len + (t.len() - pos));
            nt.extend_from_slice(top2.as_bytes());
            nt.extend_from_slice(&t[pos..]);
            t = nt;
            pos = 0;
            word.clear();
            wlen = 0;
        } else if wlen + w <= cols as i64 - top2len as i64 {
            out.push('\n');
            len = 0;
            // $text = $top2 . $word . $c . $text
            let mut nt = Vec::with_capacity(top2len + word.len() + ch.text.len() + (t.len() - pos));
            nt.extend_from_slice(top2.as_bytes());
            nt.extend_from_slice(word.as_bytes());
            nt.extend_from_slice(ch.text.as_bytes());
            nt.extend_from_slice(&t[pos..]);
            t = nt;
            pos = 0;
            word.clear();
            wlen = 0;
        } else {
            out.push_str(&word);
            out.push('\n');
            len = 0;
            let mut nt = Vec::with_capacity(top2len + ch.text.len() + (t.len() - pos));
            nt.extend_from_slice(top2.as_bytes());
            nt.extend_from_slice(ch.text.as_bytes());
            nt.extend_from_slice(&t[pos..]);
            t = nt;
            pos = 0;
            word.clear();
            wlen = 0;
        }
    }
}

/// `Text::CharWidth::mbswidth($string)` — display width; control
/// chars contribute -1 like perl (callers guard with defined checks).
pub fn width(s: &str) -> i64 {
    let b = s.as_bytes();
    let mut pos = 0usize;
    let mut total = 0i64;
    while pos < b.len() {
        let (ch, used) = extract(&b[pos..]);
        pos += used.max(1);
        if ch.width >= 0 {
            total += ch.width as i64;
        }
    }
    total
}

/// `Debconf::Encoding::to_Unicode` — locale charmap → UTF-8 decode.
/// charmap is UTF-8 in practice → validates/decodes the byte string.
pub fn to_unicode(s: &str) -> String {
    // perl returns the string unchanged when already utf8-flagged;
    // our strings are always UTF-8 — decode lossily for invalid bytes.
    String::from_utf8_lossy(s.as_bytes()).into_owned()
}

/// `Debconf::Encoding::convert($from, $string)` — Text::Iconv
/// $from→$charmap. charmap=UTF-8 here.
pub fn convert(from: &str, s: &str) -> String {
    let cm = charmap();
    if from.eq_ignore_ascii_case("utf-8") || from.eq_ignore_ascii_case("utf8") {
        // UTF-8 → UTF-8: identity on bytes (perl keeps the byte string)
        return s.to_string();
    }
    if cm.eq_ignore_ascii_case("utf-8") || cm.eq_ignore_ascii_case("utf8") {
        return match from.to_ascii_uppercase().as_str() {
            "ISO-8859-1" | "LATIN1" | "ISO8859-1" | "ISO_8859-1" => {
                s.bytes().map(char::from).collect::<String>()
            }
            "US-ASCII" | "ASCII" => s
                .bytes()
                .map(|b| if b < 0x80 { char::from(b) } else { '\u{fffd}' })
                .collect(),
            _ => String::from_utf8_lossy(s.as_bytes()).into_owned(),
        };
    }
    String::from_utf8_lossy(s.as_bytes()).into_owned()
}
