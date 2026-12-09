//! `Debconf::Config::getopt` — Getopt::Long `bundling` pass shared by
//! `debconf` and `debconf-communicate`.
//!
//! Verified against perl Getopt::Long (Configure('bundling') only):
//! - long names case-insensitive, unique-prefix abbrev, aliases usable
//!   in `--` position too (`--f`, `--P` work)
//! - bundled shorts are case-SENSITIVE (`-F`, `-T`, `-t` all unknown)
//! - `-p=x` keeps the `=` in the value; `--p=x` strips it
//! - error names: requires-arg uses the resolved display name
//!   (alias `o`/`f`/`p`/`h` or completed long name); does-not-take
//!   uses the same; unknown long names are lowercased, unknown
//!   bundled chars keep their case
//! - `--=x` reports "Unknown option: =x"
//! - `help` exits immediately mid-bundle; other errors accumulate and
//!   `GetOptions` fails → showusage at end

use crate::db::config as dbconf;

pub struct GotOpt {
    pub frontend: Option<String>,
    pub priority: Option<String>,
    pub terse: bool,
    pub owner: Option<String>,
    /// positional args remaining (Getopt::Long permutes).
    pub positional: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Frontend,
    Priority,
    Terse,
    Help,
    Owner,
}

#[derive(Clone, Copy)]
struct Spec {
    long: &'static str,
    alias: Option<char>,
    takes_arg: bool,
    kind: Kind,
}

fn specs(have_owner: bool) -> Vec<Spec> {
    let mut v = vec![
        Spec {
            long: "frontend",
            alias: Some('f'),
            takes_arg: true,
            kind: Kind::Frontend,
        },
        Spec {
            long: "priority",
            alias: Some('p'),
            takes_arg: true,
            kind: Kind::Priority,
        },
        Spec {
            long: "terse",
            alias: None,
            takes_arg: false,
            kind: Kind::Terse,
        },
        Spec {
            long: "help",
            alias: Some('h'),
            takes_arg: false,
            kind: Kind::Help,
        },
    ];
    if have_owner {
        v.push(Spec {
            long: "owner",
            alias: Some('o'),
            takes_arg: true,
            kind: Kind::Owner,
        });
    }
    v
}

fn showusage(usage: &str) -> ! {
    eprintln!("{}", usage);
    let extra = "  -f,  --frontend\t\tSpecify debconf frontend to use.\n  -p,  --priority\t\tSpecify minimum priority question to show.\n       --terse\t\t\tEnable terse mode.\n";
    eprint!("{}", extra);
    std::process::exit(1);
}

/// Resolve a `--name` (pre-`=` part) to (spec, display-name).
/// Display name: alias match → the alias char; long/prefix → long name.
fn resolve_long<'a>(name: &str, sp: &'a [Spec]) -> Option<(&'a Spec, String)> {
    let lc = name.to_lowercase();
    // exact long name
    if let Some(s) = sp.iter().find(|s| s.long == lc) {
        return Some((s, s.long.to_string()));
    }
    // exact single-char alias
    if lc.chars().count() == 1 {
        let c = lc.chars().next().unwrap();
        if let Some(s) = sp.iter().find(|s| s.alias == Some(c)) {
            return Some((s, c.to_string()));
        }
    }
    // unique prefix of long names (auto_abbrev)
    let m: Vec<&Spec> = sp.iter().filter(|s| s.long.starts_with(&lc)).collect();
    if m.len() == 1 {
        return Some((m[0], m[0].long.to_string()));
    }
    None
}

/// `Getopt::Long::GetOptions(...) || $showusage->()`.
pub fn config_getopt(usage: &str, have_owner: bool, args: &[String]) -> GotOpt {
    // `return unless grep { /^-/ } @ARGV`
    if !args.iter().any(|a| a.starts_with('-')) {
        return GotOpt {
            frontend: None,
            priority: None,
            terse: false,
            owner: None,
            positional: args.to_vec(),
        };
    }
    let sp = specs(have_owner);
    let mut g = GotOpt {
        frontend: None,
        priority: None,
        terse: false,
        owner: None,
        positional: Vec::new(),
    };
    let mut failed = false;
    let mut i = 0usize;
    let mut opts_done = false;
    while i < args.len() {
        let a = args[i].clone();
        if !opts_done && a == "--" {
            opts_done = true;
            i += 1;
            continue;
        }
        if !opts_done && a.len() > 1 && a.starts_with('-') {
            if let Some(long) = a.strip_prefix("--") {
                let (name, eq) = match long.find('=') {
                    Some(p) => (&long[..p], Some(long[p + 1..].to_string())),
                    None => (long, None),
                };
                match resolve_long(name, &sp) {
                    None => {
                        if name.is_empty() {
                            // "--=x" → perl reports "=x"
                            eprintln!("Unknown option: ={}", eq.clone().unwrap_or_default());
                        } else {
                            eprintln!("Unknown option: {}", name.to_lowercase());
                        }
                        failed = true;
                    }
                    Some((spec, disp)) => {
                        if spec.takes_arg {
                            let val = match &eq {
                                Some(v) if !v.is_empty() => v.clone(),
                                Some(_) => {
                                    // "--name=" → requires an argument
                                    eprintln!("Option {} requires an argument", disp);
                                    failed = true;
                                    i += 1;
                                    continue;
                                }
                                None => {
                                    i += 1;
                                    if i >= args.len() {
                                        eprintln!("Option {} requires an argument", disp);
                                        failed = true;
                                        break;
                                    }
                                    args[i].clone()
                                }
                            };
                            apply(&mut g, spec.kind, &val, usage);
                        } else if eq.is_some() {
                            eprintln!("Option {} does not take an argument", disp);
                            failed = true;
                        } else {
                            apply(&mut g, spec.kind, "", usage);
                        }
                    }
                }
                i += 1;
                continue;
            }
            // bundled short options (case-sensitive)
            let chars: Vec<char> = a[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                let c = chars[j];
                let spec = sp.iter().find(|s| s.alias == Some(c)).copied();
                match spec {
                    None => {
                        eprintln!("Unknown option: {}", c);
                        failed = true;
                        j += 1;
                    }
                    Some(spec) => {
                        if spec.takes_arg {
                            // rest of arg is the value, verbatim ('=' kept)
                            let rest: String = chars[j + 1..].iter().collect();
                            let val = if rest.is_empty() {
                                i += 1;
                                if i >= args.len() {
                                    eprintln!("Option {} requires an argument", c);
                                    failed = true;
                                    break;
                                }
                                args[i].clone()
                            } else {
                                rest
                            };
                            apply(&mut g, spec.kind, &val, usage);
                            j = chars.len();
                        } else {
                            apply(&mut g, spec.kind, "", usage);
                            j += 1;
                        }
                    }
                }
            }
            i += 1;
            continue;
        }
        g.positional.push(a);
        i += 1;
    }
    if failed {
        showusage(usage);
    }
    g
}

fn apply(g: &mut GotOpt, kind: Kind, val: &str, usage: &str) {
    match kind {
        Kind::Frontend => {
            dbconf::set_frontend(val);
            dbconf::set_frontend_forced(Some("1"));
            g.frontend = Some(val.to_string());
        }
        Kind::Priority => {
            dbconf::set_priority(val);
            g.priority = Some(val.to_string());
        }
        Kind::Terse => {
            dbconf::set_terse("true");
            g.terse = true;
        }
        Kind::Owner => {
            g.owner = Some(val.to_string());
        }
        Kind::Help => showusage(usage),
    }
}

// ------------------------------------------------------------------
// Config::getopt with caller-supplied specs (`@_` appended to the
// fixed frontend/priority/terse/help list). All current callers use
// flag specs only; `name!` registers negated forms `noname` and
// `no-name` (Getopt/Long.pm:912-917).
// ------------------------------------------------------------------

/// A caller spec like `"unseen-only|u"` or `"reload!"`.
#[derive(Clone, Debug)]
pub struct FlagSpec {
    /// canonical long name (first `|`-part, minus `!`/`=` sigils)
    pub name: String,
    /// single-char aliases from remaining `|`-parts
    pub aliases: Vec<char>,
    /// `name!` — negatable; `--noname`/`--no-name` set false
    pub negatable: bool,
}

impl FlagSpec {
    /// Parse a Getopt::Long spec string. Only flag specs (`name`,
    /// `name|alias`, `name!`) are supported.
    pub fn parse(spec: &str) -> FlagSpec {
        let mut negatable = false;
        let mut s = spec;
        if let Some(stripped) = s.strip_suffix('!') {
            negatable = true;
            s = stripped;
        }
        if let Some(p) = s.find('=') {
            s = &s[..p];
        }
        let mut parts = s.split('|');
        let name = parts.next().unwrap_or("").to_string();
        let mut aliases = Vec::new();
        for p in parts {
            let mut cs = p.chars();
            if let (Some(c), None) = (cs.next(), cs.next()) {
                aliases.push(c);
            }
        }
        FlagSpec {
            name,
            aliases,
            negatable,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum XKind {
    Frontend,
    Priority,
    Terse,
    Help,
    Extra(usize),
}

struct OpKey {
    key: String,
    kind: XKind,
    takes_arg: bool,
    /// ambiguity dedup identity: canonical name, "no"-prefixed for
    /// negated `!` entries (Getopt/Long.pm:1036-1040).
    canonical: String,
    negated: bool,
}

fn op_keys(extras: &[FlagSpec]) -> Vec<OpKey> {
    let mut v = vec![
        ("frontend", XKind::Frontend, true, "frontend", false),
        ("f", XKind::Frontend, true, "frontend", false),
        ("priority", XKind::Priority, true, "priority", false),
        ("p", XKind::Priority, true, "priority", false),
        ("terse", XKind::Terse, false, "terse", false),
        ("help", XKind::Help, false, "help", false),
        ("h", XKind::Help, false, "help", false),
    ]
    .into_iter()
    .map(|(key, kind, takes_arg, canonical, negated)| OpKey {
        key: key.to_string(),
        kind,
        takes_arg,
        canonical: canonical.to_string(),
        negated,
    })
    .collect::<Vec<_>>();
    for (i, sp) in extras.iter().enumerate() {
        let canon = sp.name.to_lowercase();
        v.push(OpKey {
            key: canon.clone(),
            kind: XKind::Extra(i),
            takes_arg: false,
            canonical: canon.clone(),
            negated: false,
        });
        for a in &sp.aliases {
            v.push(OpKey {
                key: a.to_string(),
                kind: XKind::Extra(i),
                takes_arg: false,
                canonical: canon.clone(),
                negated: false,
            });
        }
        if sp.negatable {
            // Getopt/Long.pm:913-914 — "no".$name and "no-".$name.
            for key in [format!("no{}", canon), format!("no-{}", canon)] {
                v.push(OpKey {
                    key,
                    kind: XKind::Extra(i),
                    takes_arg: false,
                    canonical: format!("no{}", canon),
                    negated: true,
                });
            }
        }
    }
    v
}

pub struct GotOptFlags {
    pub inner: GotOpt,
    /// flag value per extra spec (true=positive, false=negated)
    pub extra: Vec<bool>,
}

/// `Config::getopt` generalized — same fixed specs plus flag extras.
pub fn config_getopt_flags(usage: &str, extras: &[FlagSpec], args: &[String]) -> GotOptFlags {
    if !args.iter().any(|a| a.starts_with('-')) {
        return GotOptFlags {
            inner: GotOpt {
                frontend: None,
                priority: None,
                terse: false,
                owner: None,
                positional: args.to_vec(),
            },
            extra: vec![false; extras.len()],
        };
    }
    let keys = op_keys(extras);
    let mut g = GotOptFlags {
        inner: GotOpt {
            frontend: None,
            priority: None,
            terse: false,
            owner: None,
            positional: Vec::new(),
        },
        extra: vec![false; extras.len()],
    };
    let mut failed = false;
    let mut i = 0usize;
    let mut opts_done = false;
    while i < args.len() {
        let a = args[i].clone();
        if !opts_done && a == "--" {
            opts_done = true;
            i += 1;
            continue;
        }
        if !opts_done && a.len() > 1 && a.starts_with('-') {
            if let Some(long) = a.strip_prefix("--") {
                let (name, eq) = match long.find('=') {
                    Some(p) => (&long[..p], Some(long[p + 1..].to_string())),
                    None => (long, None),
                };
                let lname = name.to_lowercase();
                // exact opctl lookup, then auto-abbrev prefix search.
                match resolve_key(&lname, &keys) {
                    Resolved::Ambiguous => {
                        failed = true;
                    }
                    Resolved::Unknown => {
                        if name.is_empty() {
                            eprintln!("Unknown option: ={}", eq.clone().unwrap_or_default());
                        } else {
                            eprintln!("Unknown option: {}", lname);
                        }
                        failed = true;
                    }
                    Resolved::Key(op) => {
                        if op.takes_arg {
                            let val = match &eq {
                                Some(v) if !v.is_empty() => v.clone(),
                                Some(_) => {
                                    eprintln!("Option {} requires an argument", op.key);
                                    failed = true;
                                    i += 1;
                                    continue;
                                }
                                None => {
                                    i += 1;
                                    if i >= args.len() {
                                        eprintln!("Option {} requires an argument", op.key);
                                        failed = true;
                                        break;
                                    }
                                    args[i].clone()
                                }
                            };
                            apply_x_val(&mut g, op, &val, usage);
                        } else if eq.is_some() {
                            eprintln!("Option {} does not take an argument", op.key);
                            failed = true;
                        } else {
                            apply_x(&mut g, op, usage);
                        }
                    }
                }
                i += 1;
                continue;
            }
            // bundled short options — single-char opctl keys only.
            let chars: Vec<char> = a[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                let c = chars[j];
                let key = c.to_string();
                let op = keys
                    .iter()
                    .find(|k| k.key == key && k.key.chars().count() == 1);
                match op {
                    None => {
                        eprintln!("Unknown option: {}", c);
                        failed = true;
                        j += 1;
                    }
                    Some(op) => {
                        if op.takes_arg {
                            let rest: String = chars[j + 1..].iter().collect();
                            let val = if rest.is_empty() {
                                i += 1;
                                if i >= args.len() {
                                    eprintln!("Option {} requires an argument", c);
                                    failed = true;
                                    break;
                                }
                                args[i].clone()
                            } else {
                                rest
                            };
                            apply_x_val(&mut g, op, &val, usage);
                            j = chars.len();
                        } else {
                            apply_x(&mut g, op, usage);
                            j += 1;
                        }
                    }
                }
            }
            i += 1;
            continue;
        }
        g.inner.positional.push(a);
        i += 1;
    }
    if failed {
        showusage(usage);
    }
    g
}

enum Resolved<'a> {
    Key(&'a OpKey),
    Unknown,
    Ambiguous,
}

/// Resolve a `--name` to an OpKey: exact key match first, then
/// auto-abbrev prefix search with canonical dedup.
fn resolve_key<'a>(lname: &str, keys: &'a [OpKey]) -> Resolved<'a> {
    if let Some(k) = keys.iter().find(|k| k.key == *lname) {
        return Resolved::Key(k);
    }
    if lname.is_empty() {
        return Resolved::Unknown;
    }
    let mut hits: Vec<&OpKey> = keys.iter().filter(|k| k.key.starts_with(lname)).collect();
    hits.sort_by(|a, b| a.key.cmp(&b.key));
    if hits.is_empty() {
        return Resolved::Unknown;
    }
    // an exact hit inside the prefix set wins
    if let Some(ex) = hits.iter().find(|k| k.key == *lname) {
        return Resolved::Key(ex);
    }
    let mut canon: Vec<&str> = Vec::new();
    for h in &hits {
        if !canon.contains(&h.canonical.as_str()) {
            canon.push(&h.canonical);
        }
    }
    if canon.len() > 1 {
        let names: Vec<&str> = hits.iter().map(|h| h.key.as_str()).collect();
        eprintln!("Option {} is ambiguous ({})", lname, names.join(", "));
        return Resolved::Ambiguous;
    }
    Resolved::Key(hits[0])
}

fn apply_x(g: &mut GotOptFlags, op: &OpKey, usage: &str) {
    match op.kind {
        XKind::Terse => {
            dbconf::set_terse("true");
            g.inner.terse = true;
        }
        XKind::Help => showusage(usage),
        XKind::Extra(i) => {
            g.extra[i] = !op.negated;
        }
        // arg-taking kinds never reach here (handled by apply_x_val)
        XKind::Frontend | XKind::Priority => {}
    }
}

fn apply_x_val(g: &mut GotOptFlags, op: &OpKey, val: &str, usage: &str) {
    match op.kind {
        XKind::Frontend => {
            dbconf::set_frontend(val);
            dbconf::set_frontend_forced(Some("1"));
            g.inner.frontend = Some(val.to_string());
        }
        XKind::Priority => {
            dbconf::set_priority(val);
            g.inner.priority = Some(val.to_string());
        }
        XKind::Help => showusage(usage),
        _ => apply_x(g, op, usage),
    }
}
