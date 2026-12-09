//! sigmaos-debconf — `dpkg-reconfigure` port.
//! Re-runs a package's config script (and confmodule maintainer
//! scripts) through debconf, then settles pending triggers.

use sigmaos_debconf::db::{self, template::Template};
use sigmaos_debconf::frontend::{
    autoselect,
    getopt::{self, FlagSpec},
    gettext,
};
use std::path::Path;
use std::process::{exit, Command};

const SCRIPT: &str = "/usr/sbin/dpkg-reconfigure";
const USAGE: &str = "Usage: dpkg-reconfigure [options] packages\n  -u,  --unseen-only\t\tShow only not yet seen questions.\n       --default-priority\tUse default priority instead of low.\n       --force\t\t\tForce reconfiguration of broken packages.\n       --no-reload\t\tDo not reload templates. (Use with caution.)";

fn errno_str(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(1) => "Operation not permitted".to_string(),
        Some(2) => "No such file or directory".to_string(),
        Some(13) => "Permission denied".to_string(),
        _ => e.to_string(),
    }
}

fn perl_chomp(s: &mut String) {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
}

/// perl `split /\t/` — literal tab split, keeps empties except
/// trailing (perl split drops trailing empty fields).
fn split_tab(line: &str) -> Vec<String> {
    let mut v: Vec<String> = line.split('\t').map(|s| s.to_string()).collect();
    while v.last().map(|s| s.is_empty()).unwrap_or(false) {
        v.pop();
    }
    v
}

/// perl `split ' ', $s` — awk split on whitespace runs.
fn split_space(s: &str) -> Vec<String> {
    s.split_whitespace().map(|x| x.to_string()).collect()
}

/// `m/Field: (.*)\n/` on command output — first match, captures to
/// end of line (no \n).
fn match_field(out: &str, field: &str) -> Option<String> {
    let needle = format!("{}: ", field);
    let pos = out.find(&needle)?;
    let rest = &out[pos + needle.len()..];
    let end = rest.find('\n').unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

/// perl backticks `` `cmd args` `` — a single string: shell when it
/// contains metacharacters, else whitespace-split direct exec.
/// Spawn failure → "".
fn backtick(cmd: &str, pkg: &str) -> String {
    let s = format!("{} {}", cmd, pkg);
    // perl do_exec3 metachar set (empirically includes parens).
    let has_meta = s.contains(|c| {
        matches!(
            c,
            '*' | '?'
                | '['
                | ']'
                | '{'
                | '}'
                | '('
                | ')'
                | '~'
                | '&'
                | '|'
                | '$'
                | ';'
                | '\''
                | '"'
                | '`'
                | '\n'
        )
    });
    let out = if has_meta {
        Command::new("sh")
            .arg("-c")
            .arg(&s)
            .stderr(std::process::Stdio::inherit())
            .output()
    } else {
        let mut it = s.split_whitespace();
        match it.next() {
            Some(prog) => Command::new(prog)
                .args(it.collect::<Vec<_>>())
                .stderr(std::process::Stdio::inherit())
                .output(),
            None => return String::new(),
        }
    };
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Err(_) => String::new(),
    }
}

/// `triggers_pending` — dpkg-query -W -f '...'.
fn triggers_pending() -> Vec<String> {
    let mut ret = Vec::new();
    let out = match Command::new("dpkg-query")
        .args([
            "-W",
            "-f",
            "${Package} ${binary:Package}\t${Triggers-Pending}\n",
        ])
        .output()
    {
        Ok(o) => o,
        Err(_) => return ret,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for raw in text.lines() {
        let mut line = raw.to_string();
        perl_chomp(&mut line);
        let f = split_tab(&line);
        // ($pkgnames, $triggers) = split /\t/ — length(undef) is 0
        // and does not warn under `use warnings`.
        let trig_len = f.get(1).map(|t| t.len()).unwrap_or(0);
        if trig_len > 0 {
            if let Some(pn) = f.first() {
                let pair = split_space(pn);
                let binpkg_len = pair.get(1).map(|b| b.len()).unwrap_or(0);
                let chosen = if binpkg_len > 0 {
                    pair[1].as_str()
                } else {
                    pair.first().map(|s| s.as_str()).unwrap_or("")
                };
                ret.push(chosen.to_string());
            }
        }
    }
    ret
}

fn euid() -> u32 {
    rustix::process::geteuid().as_raw()
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // DEBCONF_USE_CDEBCONF → exec cdebconf variant; fall through on
    // exec failure like perl.
    if let Ok(v) = std::env::var("DEBCONF_USE_CDEBCONF") {
        if !v.is_empty() {
            use std::os::unix::process::CommandExt;
            let e = Command::new("/usr/lib/cdebconf/dpkg-reconfigure")
                .args(&args)
                .exec();
            eprintln!(
                "Can't exec \"/usr/lib/cdebconf/dpkg-reconfigure\": {} at {} line 10.",
                errno_str(&e),
                SCRIPT
            );
        }
    }

    // Config->priority('low') — before Db->load
    dbconf_set_priority_low();

    let usage = gettext(USAGE);
    let g = getopt::config_getopt_flags(
        &usage,
        &[
            FlagSpec::parse("unseen-only|u"),
            FlagSpec::parse("default-priority"),
            FlagSpec::parse("force"),
            FlagSpec::parse("reload!"),
        ],
        &args,
    );
    let unseen_only = g.extra[0];
    let default_priority = g.extra[1];
    let force = g.extra[2];
    let reload = g.extra[3];

    if euid() != 0 {
        // sprintf(gettext("%s must be run as root"), $0)
        eprintln!("{} {}", SCRIPT, gettext("must be run as root"));
        exit(1);
    }

    if let Err(e) = db::db_load() {
        eprint!("{}", e);
        return std::process::ExitCode::from(255);
    }

    if default_priority {
        // Debconf::Question->get('debconf/priority')->value — dies on
        // missing question (Can't call method ... line 47).
        match sigmaos_debconf::db::question::Question::get("debconf/priority") {
            Some(q) => {
                let v = q.value();
                sigmaos_debconf::db::config::set_priority(&v);
            }
            None => {
                eprintln!(
                    "Can't call method \"value\" on an undefined value at {} line 47.",
                    SCRIPT
                );
                return std::process::ExitCode::from(255);
            }
        }
    }

    {
        let fe = sigmaos_debconf::db::config::frontend();
        if fe.to_lowercase() == "noninteractive" && !sigmaos_debconf::db::config::frontend_forced()
        {
            sigmaos_debconf::db::config::set_frontend("dialog");
        }
    }

    let frontend = autoselect::make_frontend();
    autoselect::set_frontend(frontend.clone());

    if !unseen_only {
        sigmaos_debconf::db::config::autoload_set("reshow", "1");
    }

    let packages = g.inner.positional.clone();
    if packages.is_empty() {
        eprintln!(
            "{}: {}",
            SCRIPT,
            gettext("please specify a package to reconfigure")
        );
        exit(1);
    }

    std::env::set_var("DEBCONF_RECONFIGURE", "1");

    // %initial_triggers — hash dedup
    let initial: std::collections::HashSet<String> = triggers_pending().into_iter().collect();

    let original_cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("getcwd() failed: {} at {} line 71.", errno_str(&e), SCRIPT);
            return std::process::ExitCode::from(255);
        }
    };
    let orig_str = original_cwd.to_string_lossy().into_owned();

    for pkg in &packages {
        {
            let mut fe = frontend.borrow_mut();
            fe.default_title(pkg);
            fe.info_q = None;
        }

        let status_out = backtick("dpkg --status", pkg);
        let version = match_field(&status_out, "Version");
        let status = match_field(&status_out, "Status");
        let package = match_field(&status_out, "Package");
        let arch = match_field(&status_out, "Architecture");

        if !force {
            let not_installed = match &status {
                None => true,
                Some(s) => s.ends_with("not-installed"),
            };
            if not_installed {
                eprintln!(
                    "{}: {}",
                    SCRIPT,
                    gettext(&format!("{} is not installed", pkg))
                );
                exit(1);
            }
            let ok = status
                .as_deref()
                .map(|s| s.ends_with(" ok installed"))
                .unwrap_or(false);
            if !ok {
                eprintln!(
                    "{}: {}",
                    SCRIPT,
                    gettext(&format!("{} is broken or not fully installed", pkg))
                );
                exit(1);
            }
        }

        // @control_paths=`dpkg-query --control-path $pkg` (chomped)
        let cp_out = backtick("dpkg-query --control-path", pkg);
        let mut control_paths: Vec<String> = cp_out
            .split('\n')
            .map(|l| {
                let mut s = l.to_string();
                perl_chomp(&mut s);
                s
            })
            .collect();
        // perl's map replaces the array; a trailing "" from split is
        // not a real line — drop it like <$fh> would never yield it.
        if cp_out.ends_with('\n') {
            control_paths.pop();
        }
        // $control_path = sub { grep /\.\Q$file\E$/ → first, chomp }
        let control_path = |file: &str| -> Option<String> {
            let suffix = format!(".{}", file);
            control_paths.iter().find(|p| p.ends_with(&suffix)).cloned()
        };

        if reload {
            if let Some(templates) = control_path("templates") {
                if Path::new(&templates).exists() {
                    // Template->load dies propagate (no eval here)
                    if let Err(e) = Template::load_file(&templates, pkg) {
                        eprint!("{}", e);
                        return std::process::ExitCode::from(255);
                    }
                }
            }
        }

        let ver_arg = version.clone().unwrap_or_default();
        for (script, phase) in [
            ("prerm", "upgrade"),
            ("preinst", "upgrade"),
            ("config", "reconfigure"),
            ("postinst", "configure"),
        ] {
            let path_script = match control_path(script) {
                Some(p) => p,
                None => continue,
            };
            if !is_executable(&path_script) {
                continue;
            }

            // maintainer-script env
            set_env_opt("DPKG_MAINTSCRIPT_PACKAGE", package.as_deref());
            set_env_opt("DPKG_MAINTSCRIPT_ARCH", arch.as_deref());
            set_env_opt("DPKG_MAINTSCRIPT_NAME", Some(script));

            let mut is_confmodule = false;
            if script != "config" {
                if let Ok(data) = std::fs::read(&path_script) {
                    let lower = data.to_ascii_lowercase();
                    is_confmodule = contains_subslice(&lower, b"confmodule");
                }
            }

            let _ = std::env::set_current_dir("/");
            if script == "config" || is_confmodule {
                let command = vec![path_script.clone(), phase.to_string(), ver_arg.clone()];
                let mut cm = autoselect::make_confmodule(&command);
                cm.owner = pkg.clone();
                while cm.communicate() {}
                if cm.exitcode > 0 {
                    exit(cm.exitcode as i32);
                }
            } else {
                run_external_pub(&[path_script.clone(), phase.to_string(), ver_arg.clone()]);
            }
            let _ = std::env::set_current_dir(&orig_str);
        }
    }

    // settle newly-pending triggers
    loop {
        let mut new_triggers: Vec<String> = Vec::new();
        for t in triggers_pending() {
            if !initial.contains(&t) {
                new_triggers.push(t);
            }
        }
        if new_triggers.is_empty() {
            break;
        }
        let _ = std::env::set_current_dir("/");
        let mut cmdargs = vec!["dpkg".to_string(), "--configure".to_string()];
        cmdargs.extend(new_triggers.iter().cloned());
        run_external_pub(&cmdargs);
        let _ = std::env::set_current_dir(&orig_str);
    }

    frontend.borrow_mut().shutdown();
    db::db_save();
    std::process::ExitCode::SUCCESS
}

fn dbconf_set_priority_low() {
    sigmaos_debconf::db::config::set_priority("low");
}

/// `$ENV{x}=$v` — undef deletes the variable.
fn set_env_opt(name: &str, v: Option<&str>) {
    match v {
        Some(s) => std::env::set_var(name, s),
        None => std::env::remove_var(name),
    }
}

/// perl `-x $file` — access(X_OK).
fn is_executable(path: &str) -> bool {
    rustix::fs::access(std::path::Path::new(path), rustix::fs::Access::EXEC_OK).is_ok()
}

fn contains_subslice(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// `run_external` — returns in perl; exits only on nonzero status.
fn run_external_pub(args: &[String]) {
    db::db_save();
    std::env::remove_var("DEBIAN_HAS_FRONTEND");
    let mut cmd = Command::new(&args[0]);
    cmd.args(&args[1..]);
    let ret: i64 = match cmd.status() {
        Ok(st) => {
            if let Some(c) = st.code() {
                (c as i64) << 8
            } else {
                use std::os::unix::process::ExitStatusExt;
                st.signal().unwrap_or(0) as i64
            }
        }
        Err(_) => -1,
    };
    // int($ret/256) — perl int() truncates toward zero
    let code = ret / 256;
    if code != 0 {
        exit(code as i32);
    }
    std::env::set_var("DEBIAN_HAS_FRONTEND", "1");
    let _ = db::db_load();
}
