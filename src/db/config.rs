//! `Debconf::Config` — debconf.conf parsing and option accessors.

use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The `$config` fields object (AUTOLOAD-backed hash).
    static FIELDS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

fn env_get(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

/// `Debconf::Config->config` / `->templates` etc via AUTOLOAD —
/// returns the field or '' when unset.
pub fn field(name: &str) -> String {
    FIELDS.with(|f| f.borrow().get(name).cloned().unwrap_or_default())
}

pub fn set_field(name: &str, value: &str) {
    FIELDS.with(|f| {
        f.borrow_mut().insert(name.to_string(), value.to_string());
    });
}

/// perl `exists $config->{$field}`.
pub fn field_exists(name: &str) -> bool {
    FIELDS.with(|f| f.borrow().contains_key(name))
}

pub fn config_value(_which: &str) -> String {
    // `Debconf::Config->config` returns the Config: stanza's driver name
    // stored under field 'config'; `->templates` likewise.
    field(_which)
}

/// Env-or-field accessors used across the db layer.
pub fn debug_value() -> String {
    if let Some(v) = env_get("DEBCONF_DEBUG") {
        return v;
    }
    field("debug")
}

pub fn nowarnings_value() -> String {
    if let Some(v) = env_get("DEBCONF_NOWARNINGS") {
        return v;
    }
    field("nowarnings")
}

pub fn c_values_value() -> String {
    if let Some(v) = env_get("DEBCONF_C_VALUES") {
        return v;
    }
    field("c_values")
}

pub fn terse_value() -> String {
    if let Some(v) = env_get("DEBCONF_TERSE") {
        return v;
    }
    let v = field("terse");
    if v.is_empty() {
        "false".to_string()
    } else {
        v
    }
}

pub fn priority_value() -> String {
    if let Some(v) = env_get("DEBIAN_PRIORITY") {
        return v;
    }
    let v = field("priority");
    if !v.is_empty() {
        return v;
    }
    // question lookup: debconf/priority — lazily resolves via db
    if let Some(q) = super::question::Question::get("debconf/priority") {
        let val = q.value();
        if !val.is_empty() {
            return val;
        }
    }
    "high".to_string()
}

/// `Debconf::Config->frontend` — env (exists) → config field (exists)
/// → debconf/frontend question (lcfirst value) → 'dialog'.
pub fn frontend() -> String {
    if let Some(v) = env_get("DEBIAN_FRONTEND") {
        return v;
    }
    if field_exists("frontend") {
        return field("frontend");
    }
    if let Some(q) = super::question::Question::get("debconf/frontend") {
        let val = lcfirst(&q.value());
        if !val.is_empty() {
            return val;
        }
    }
    "dialog".to_string()
}

/// `Debconf::Config->frontend($v)` setter.
pub fn set_frontend(v: &str) {
    set_field("frontend", v);
}

/// `Debconf::Config->frontend_forced` — truthy perl semantics.
pub fn frontend_forced() -> bool {
    perl_truthy(&field("frontend_forced"))
}

/// `Debconf::Config->frontend_forced($v)` — set when arg defined or
/// DEBIAN_FRONTEND exists.
pub fn set_frontend_forced(v: Option<&str>) {
    if v.is_some() || env_get("DEBIAN_FRONTEND").is_some() {
        set_field("frontend_forced", v.unwrap_or(""));
    }
}

/// perl truthiness: undef/''/'0' are false.
pub fn perl_truthy(s: &str) -> bool {
    !s.is_empty() && s != "0"
}

/// `Debconf::Config->priority` — env → field(exists) → question →
/// 'high'.
pub fn priority() -> String {
    if let Some(v) = env_get("DEBIAN_PRIORITY") {
        return v;
    }
    if field_exists("priority") {
        return field("priority");
    }
    if let Some(q) = super::question::Question::get("debconf/priority") {
        let val = q.value();
        if !val.is_empty() {
            return val;
        }
    }
    "high".to_string()
}

/// `Debconf::Config->priority($v)` — validates; invalid values warn
/// via perl `warn` (location suffix at Config.pm:223/224) and are
/// not stored.
pub fn set_priority(v: &str) {
    if !super::priority::valid(v) {
        // Debconf::Log::warn — "debconf: ..." unless nowarnings=yes.
        super::driver::warn(&[format!("Ignoring invalid priority \"{}\"", v)]);
        super::driver::warn(&[format!(
            "Valid priorities are: {}",
            super::priority::list().join(" ")
        )]);
    } else {
        set_field("priority", v);
    }
}

/// `Debconf::Config->terse` — env(exists) → field(exists) → 'false'.
pub fn terse() -> String {
    if let Some(v) = env_get("DEBCONF_TERSE") {
        return v;
    }
    if field_exists("terse") {
        return field("terse");
    }
    "false".to_string()
}

/// `Debconf::Config->terse($v)` setter.
pub fn set_terse(v: &str) {
    set_field("terse", v);
}

/// `Debconf::Config->nowarnings` — env → field(exists) → 'false'.
pub fn nowarnings() -> String {
    if let Some(v) = env_get("DEBCONF_NOWARNINGS") {
        return v;
    }
    if field_exists("nowarnings") {
        return field("nowarnings");
    }
    "false".to_string()
}

/// `Debconf::Config->debug` — env → field(exists) → ''.
pub fn debug() -> String {
    if let Some(v) = env_get("DEBCONF_DEBUG") {
        return v;
    }
    if field_exists("debug") {
        return field("debug");
    }
    String::new()
}

/// `Debconf::Config->admin_email` — env → field(exists) → 'root'.
pub fn admin_email() -> String {
    if let Some(v) = env_get("DEBCONF_ADMIN_EMAIL") {
        return v;
    }
    if field_exists("admin_email") {
        return field("admin_email");
    }
    "root".to_string()
}

/// `Debconf::Config->noninteractive_seen`.
pub fn noninteractive_seen() -> String {
    if let Some(v) = env_get("DEBCONF_NONINTERACTIVE_SEEN") {
        return v;
    }
    if field_exists("noninteractive_seen") {
        return field("noninteractive_seen");
    }
    "false".to_string()
}

/// `Debconf::Config->c_values`.
pub fn c_values() -> String {
    if let Some(v) = env_get("DEBCONF_C_VALUES") {
        return v;
    }
    if field_exists("c_values") {
        return field("c_values");
    }
    "false".to_string()
}

/// AUTOLOAD fields `reshow`, `log`, etc — field(exists) ? value : ''.
pub fn autoload_field(name: &str) -> String {
    if field_exists(name) {
        field(name)
    } else {
        String::new()
    }
}

/// AUTOLOAD setter for arbitrary config fields.
pub fn autoload_set(name: &str, value: &str) {
    set_field(name, value);
}

fn lcfirst(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn frontend_value() -> String {
    if let Some(v) = env_get("DEBIAN_FRONTEND") {
        return v;
    }
    let v = field("frontend");
    if !v.is_empty() {
        return v;
    }
    if let Some(q) = super::question::Question::get("debconf/frontend") {
        let val = q.value();
        let lc = lcfirst(&val);
        if !lc.is_empty() {
            return lc;
        }
    }
    "dialog".to_string()
}

/// `getpwuid($>)[7]` — home directory of the effective uid, from
/// /etc/passwd (last colon-separated field of the matching line).
fn euid_home() -> String {
    let euid = rustix::process::geteuid().as_raw();
    if let Ok(data) = std::fs::read("/etc/passwd") {
        for line in String::from_utf8_lossy(&data).lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() >= 7 && f[2].parse::<u32>().ok() == Some(euid) {
                return f[5].to_string();
            }
        }
    }
    String::new()
}

/// `@config_files` — a package global initialized once at BEGIN time.
/// NOTE: perl's `for my $file (@config_files)` aliases each element,
/// so `load` permanently rewrites scanned entries with the DPKG_ROOT
/// prefix; a later load then double-prefixes and finds nothing.
fn config_files() -> &'static std::sync::Mutex<Vec<String>> {
    static FILES: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| {
        let mut files = vec![
            "/etc/debconf.conf".to_string(),
            "/usr/share/debconf/debconf.conf".to_string(),
        ];
        if let Some(custom) = env_get("DEBCONF_SYSTEMRC") {
            files.insert(0, custom);
        } else {
            files.insert(0, format!("{}/.debconfrc", euid_home()));
        }
        std::sync::Mutex::new(files)
    })
}

/// `Debconf::Config->_hashify($text, $hash)` — parse "Key: value" lines,
/// `${VAR}` env expansion, comments/blank skipping. Returns line count.
fn hashify(text: &[u8], into: &mut HashMap<String, String>) -> usize {
    // $text =~ s/\$\{([^}]+)\}/$ENV{$1}/eg — byte-level ${VAR} expansion
    let expanded = expand_env(text);
    let s = String::from_utf8_lossy(&expanded);
    let mut count = 0usize;
    for raw in s.split('\n') {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        count += 1;
        // my ($key,$value)=split(/\s*:\s*/, $line, 2)
        if let Some(pos) = find_colon_sep(line) {
            let mut key = line[..pos.0].to_string();
            // \s* before colon already excluded by find_colon_sep? —
            // replicate: key = part before \s*:, value = after :\s*
            key = key.trim_end().to_string();
            let key = key.replace('-', "_").to_lowercase();
            if key.is_empty() {
                die_parse();
            }
            into.insert(key, line[pos.1..].to_string());
        } else {
            // split with no match → $key=whole line, $value=undef
            let key = line.replace('-', "_").to_lowercase();
            if key.is_empty() {
                die_parse();
            }
            into.insert(key, String::new());
        }
    }
    count
}

fn die_parse() -> ! {
    // die "Parse error" — real perl appends " at FILE line N."
    // Config.pm _hashify die is at line ~52 (version-dependent); the
    // observed message on this host:
    eprintln!("Parse error at /usr/share/perl5/Debconf/Config.pm line 52.\n");
    std::process::exit(255);
}

/// split /\s*:\s*/ limit 2 — separator = optional ws + ':' + optional ws.
/// Returns (key_end_exclusive_of_ws, value_start).
fn find_colon_sep(line: &str) -> Option<(usize, usize)> {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b':' {
            // \s* before ':' is part of separator → key ends before ws
            let mut ke = i;
            while ke > 0 && is_ws(b[ke - 1]) {
                ke -= 1;
            }
            let mut vs = i + 1;
            while vs < b.len() && is_ws(b[vs]) {
                vs += 1;
            }
            return Some((ke, vs));
        }
        i += 1;
    }
    None
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `${VAR}` → $ENV{VAR} substitution (undefined → empty, no warning —
/// perl s///e doesn't warn for missing env? it does warn "uninitialized"
/// only under `use warnings` for $ENV{$1} — Config.pm has warnings on!
/// But env vars that don't exist give undef → warns. Replicate: warn).
fn expand_env(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'$' && i + 1 < text.len() && text[i + 1] == b'{' {
            if let Some(end) = text[i + 2..].iter().position(|&b| b == b'}') {
                let end = i + 2 + end;
                let var = String::from_utf8_lossy(&text[i + 2..end]).into_owned();
                match env_get(&var) {
                    Some(v) => out.extend_from_slice(v.as_bytes()),
                    None => {
                        // perl: uninitialized value in join? Actually
                        // $ENV{$1} undef → s///e inserts "" with warning
                        // "Use of uninitialized value $ENV{"X"} in
                        // substitution"? The observed behaviour warns.
                        warn_env_uninit(&var);
                    }
                }
                i = end + 1;
                continue;
            }
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

fn warn_env_uninit(var: &str) {
    // perl warning dedup per process
    thread_local! {
        static WARNED: RefCell<std::collections::HashSet<String>> =
            RefCell::new(std::collections::HashSet::new());
    }
    let msg = format!(
        "Use of uninitialized value $ENV{{\"{}\"}} in substitution (s///) at \
         /usr/share/perl5/Debconf/Config.pm line 46.",
        var
    );
    WARNED.with(|w| {
        if w.borrow_mut().insert(msg.clone()) {
            let _ =
                std::io::Write::write_all(&mut std::io::stderr(), format!("{}\n", msg).as_bytes());
        }
    });
}

/// `Debconf::Config->load($cf, @defaults)` — parse the config file and
/// makedriver every stanza.
pub fn load_config_file(cf: Option<&str>) -> Result<(), String> {
    load_config_file_defaults(cf, &[])
}

/// `Debconf::Config->load($cf, @defaults)` — @defaults are extra
/// stanza params applied before each stanza's own fields.
pub fn load_config_file_defaults(
    cf: Option<&str>,
    defaults: &[(&str, &str)],
) -> Result<(), String> {
    // defaults are extra stanza params (rarely used)
    let cf_owned;
    let cf_path: &str = match cf {
        Some(c) => c,
        None => {
            // `for my $file (@config_files)` aliases — the DPKG_ROOT
            // prefix is written back into the global list for every
            // entry scanned (up to and including the match).
            let mut found: Option<String> = None;
            let mut last_errno: Option<i32> = None;
            {
                let mut files = config_files().lock().unwrap();
                for f in files.iter_mut() {
                    if env_get("DPKG_ROOT").is_some() {
                        *f = format!("{}{}", env_get("DPKG_ROOT").unwrap(), f);
                    }
                    if std::path::Path::new(f.as_str()).exists() {
                        found = Some(f.clone());
                        break;
                    }
                    last_errno = Some(2); // ENOENT from the failed -e
                }
            }
            match found {
                Some(f) => {
                    cf_owned = f;
                    &cf_owned
                }
                None => {
                    // die "No config file found" — $! is ENOENT from
                    // the last failed stat, so perl exits 2.
                    eprintln!(
                        "No config file found at /usr/share/perl5/Debconf/Config.pm line 87."
                    );
                    std::process::exit(last_errno.unwrap_or(2));
                }
            }
        }
    };

    let data = match std::fs::read(cf_path) {
        Ok(d) => d,
        Err(e) => {
            // die "$cf: $!\n" — trailing newline suppresses the
            // location suffix; exit status is $! (the errno).
            eprintln!("{}: {}", cf_path, errno_str(&e));
            std::process::exit(e.raw_os_error().unwrap_or(1));
        }
    };

    // First stanza → $config fields (Config:/Templates: keys).
    let _config_map: HashMap<String, String> = HashMap::new();
    // split on blank lines (\n\n) — perl local $/= "\n\n"
    let mut stanzas: Vec<&[u8]> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i + 1 < data.len() {
        if data[i] == b'\n' && data[i + 1] == b'\n' {
            stanzas.push(&data[start..i]);
            i += 2;
            start = i;
            continue;
        }
        i += 1;
    }
    if start < data.len() {
        stanzas.push(&data[start..]);
    }

    // `1 until _hashify(<$fh>, $config) || eof` — consume stanzas until
    // one yields ≥1 field line or EOF; each consumed stanza is merged
    // (empty ones contribute nothing).
    let mut config_map: HashMap<String, String> = HashMap::new();
    let mut consumed = 0usize;
    for stanza in &stanzas {
        consumed += 1;
        if hashify(stanza, &mut config_map) > 0 {
            break;
        }
    }
    if consumed > stanzas.len() {
        consumed = stanzas.len();
    }

    // Store the parsed config fields (they ARE the Config:/Templates:
    // names plus global options like Priority:, Frontend:).
    FIELDS.with(|f| {
        let mut f = f.borrow_mut();
        f.clear();
        for (k, v) in &config_map {
            f.insert(k.clone(), v.clone());
        }
    });

    if !config_map.contains_key("config") {
        eprintln!("debconf: Config database not specified in config file.\n");
        std::process::exit(1);
    }
    if !config_map.contains_key("templates") {
        eprintln!("debconf: Template database not specified in config file.\n");
        std::process::exit(1);
    }
    if config_map.contains_key("sigils") || config_map.contains_key("smileys") {
        eprintln!(
            "debconf: The Sigils and Smileys options in the config file are no longer used. Please remove them.\n"
        );
    }

    // Remaining stanzas → makedriver each.
    for (n, stanza) in stanzas.iter().enumerate().skip(consumed) {
        let mut params: HashMap<String, String> = HashMap::new();
        for (k, v) in defaults {
            params.insert(k.to_string(), v.to_string());
        }
        if env_get("DEBCONF_DB_REPLACE").is_some() {
            params.insert("readonly".to_string(), "true".to_string());
        }
        if let Some(root) = env_get("DPKG_ROOT") {
            params.insert("root".to_string(), root);
        }
        if hashify(stanza, &mut params) == 0 {
            continue;
        }
        let plist: Vec<(String, String)> = params.into_iter().collect();
        if let Err(e) = super::makedriver(&plist) {
            // eval { makedriver } — $@ is the die message
            eprintln!(
                "debconf: Problem setting up the database defined by stanza {} of {}.\n",
                n + 1,
                cf_path
            );
            // die $@ — message already ends with \n usually
            eprint!("{}", e);
            if !e.ends_with('\n') {
                eprintln!(" at /usr/share/perl5/Debconf/Db.pm line 49.");
            }
            std::process::exit(255);
        }
    }

    // DEBCONF_DB_REPLACE / OVERRIDE / FALLBACK env drivers.
    if let Some(replace) = env_get("DEBCONF_DB_REPLACE") {
        let name = env_to_driver(
            &replace,
            &[("name".to_string(), "_ENV_REPLACE".to_string())],
        );
        set_field("config", &name);
        super::makedriver(&[
            ("driver".to_string(), "Pipe".to_string()),
            ("name".to_string(), "_ENV_REPLACE_templates".to_string()),
            ("infd".to_string(), "none".to_string()),
            ("outfd".to_string(), "none".to_string()),
        ])?;
        let templates = field("templates");
        super::makedriver(&[
            ("driver".to_string(), "Stack".to_string()),
            ("name".to_string(), "_ENV_stack_templates".to_string()),
            (
                "stack".to_string(),
                format!("_ENV_REPLACE_templates, {}", templates),
            ),
        ])?;
        set_field("templates", "_ENV_stack_templates");
    }

    let mut finalstack = vec![field("config")];
    if let Some(over) = env_get("DEBCONF_DB_OVERRIDE") {
        let name = env_to_driver(&over, &[("name".to_string(), "_ENV_OVERRIDE".to_string())]);
        finalstack.insert(0, name);
    }
    if let Some(fb) = env_get("DEBCONF_DB_FALLBACK") {
        let name = env_to_driver(
            &fb,
            &[
                ("name".to_string(), "_ENV_FALLBACK".to_string()),
                ("readonly".to_string(), "true".to_string()),
            ],
        );
        finalstack.push(name);
    }
    if finalstack.len() > 1 {
        super::makedriver(&[
            ("driver".to_string(), "Stack".to_string()),
            ("name".to_string(), "_ENV_stack".to_string()),
            ("stack".to_string(), finalstack.join(", ")),
        ])?;
        set_field("config", "_ENV_stack");
    }

    Ok(())
}

/// `Debconf::Config->_env_to_driver($value, %defaults)`.
fn env_to_driver(value: &str, defaults: &[(String, String)]) -> String {
    // m/^(\w+)(?:{(.*)})?$/
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i == 0 {
        return String::new();
    }
    let name = &value[..i];
    let rest = &value[i..];
    let options = if rest.starts_with('{') && rest.ends_with('}') && rest.len() >= 2 {
        Some(&rest[1..rest.len() - 1])
    } else {
        None
    };
    // `return $name if Debconf::DbDriver->driver($name)` — an existing
    // named driver is used directly.
    if super::driver_by_name(name).is_some() {
        return name.to_string();
    }
    let mut hash: Vec<(String, String)> = defaults.to_vec();
    hash.push(("driver".to_string(), name.to_string()));
    if let Some(opts) = options {
        for opt in opts.split(' ') {
            if opt.is_empty() {
                continue;
            }
            if let Some(colon) = opt.find(':') {
                let k = &opt[..colon];
                let v = &opt[colon + 1..];
                hash.push((k.to_string(), v.to_string()));
            } else {
                hash.push(("filename".to_string(), opt.to_string()));
            }
        }
    }
    match super::makedriver(&hash) {
        Ok(d) => d.name().to_string(),
        Err(_) => String::new(),
    }
}

fn errno_str(e: &std::io::Error) -> String {
    let raw = e.raw_os_error().unwrap_or(0);
    let s = std::io::Error::from_raw_os_error(raw).to_string();
    s.strip_suffix(&format!(" (os error {})", raw))
        .unwrap_or(&s)
        .to_string()
}

/// Reset for tests.
pub fn reset() {
    FIELDS.with(|f| f.borrow_mut().clear());
}
