//! sigmaos-debconf — `dpkg-preconfigure` port.
//! Extracts templates from .deb packages via apt-extracttemplates and
//! runs each package's config script through debconf's ConfModule.

use sigmaos_debconf::db::{self, template::Template};
use sigmaos_debconf::frontend::{
    autoselect,
    frontend::path_find,
    getopt::{self, FlagSpec},
    gettext, warn,
};
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process::{exit, Command};

const SCRIPT: &str = "/usr/sbin/dpkg-preconfigure";
const USAGE: &str = "Usage: dpkg-preconfigure [options] [debs]\n       --apt\t\t\tApt mode.";

fn errno_str(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(1) => "Operation not permitted".to_string(),
        Some(2) => "No such file or directory".to_string(),
        Some(6) => "No such device or address".to_string(),
        Some(13) => "Permission denied".to_string(),
        _ => e.to_string(),
    }
}

/// perl `chomp` with $/="\n" — strips \n and a preceding \r.
fn perl_chomp(s: &mut String) {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
}

/// `split /\s/, $line` — awk-style: runs of perl whitespace, no
/// leading empty field, trailing empties dropped.
fn perl_split_ws(line: &str) -> Vec<String> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && is_ws(b[i]) {
            i += 1;
        }
        let start = i;
        while i < b.len() && !is_ws(b[i]) {
            i += 1;
        }
        if start < i {
            out.push(line[start..i].to_string());
        }
    }
    out
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// File::Path::remove_tree($tree, {safe=>1, keep_root=>1}).
/// safe: skip non-writable non-symlink entries; keep_root: the top
/// directory itself is preserved (contents removed). Errors are
/// reported like File::Path's _carp warnings.
fn remove_tree(path: &str) {
    let p = Path::new(path);
    let md = match std::fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(_) => return, // nonexistent → silent no-op
    };
    if md.is_dir() {
        remove_dir_contents(p, true);
    } else {
        remove_entry(p);
    }
}

fn remove_dir_contents(dir: &Path, is_root: bool) {
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) => {
            eprintln!(
                "remove_tree: cannot opendir for {}: {}",
                dir.display(),
                errno_str(&e)
            );
            return;
        }
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let md = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if md.is_dir() {
            remove_dir_contents(&p, false);
            let _ = std::fs::remove_dir(&p);
        } else {
            remove_entry(&p);
        }
    }
    if !is_root {
        let _ = std::fs::remove_dir(dir);
    }
}

fn remove_entry(p: &Path) {
    // safe=>1: skip files that are neither writable nor symlinks.
    let writable = std::fs::metadata(p)
        .map(|m| {
            use std::os::unix::fs::PermissionsExt;
            // approximation of -w: any write bit set
            m.permissions().mode() & 0o222 != 0
        })
        .unwrap_or(false);
    let is_link = std::fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if !writable && !is_link {
        return;
    }
    let _ = std::fs::remove_file(p);
}

/// File::Path::make_path — create all components.
fn make_path(path: &str) {
    if let Err(e) = std::fs::create_dir_all(path) {
        eprintln!(
            "make_path: failed to create directory {}: {}",
            path,
            errno_str(&e)
        );
    }
}

/// `debconf: apt-extracttemplates failed: %s` with raw $? status.
fn batch_failed(status: &std::process::ExitStatus) {
    let code = if let Some(c) = status.code() {
        c << 8
    } else {
        use std::os::unix::process::ExitStatusExt;
        status.signal().unwrap_or(0)
    };
    batch_failed_status(code);
}

fn batch_failed_status(code: i32) {
    eprintln!(
        "debconf: {}",
        gettext(&format!("apt-extracttemplates failed: {}", code))
    );
}

/// One apt-extracttemplates batch (the fork'd grandchild in perl).
/// Output is captured and appended to `buffer` in batch order.
fn run_batch(
    collect: &[String],
    tempdir: &str,
    buffer: &mut Vec<u8>,
    show_progress: bool,
    progress: &mut usize,
    total_debs: usize,
) {
    let mut cmd = Command::new("apt-extracttemplates");
    cmd.arg("--tempdir")
        .arg(tempdir)
        .args(collect)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit());
    match cmd.output() {
        Ok(out) => {
            if !out.status.success() {
                batch_failed(&out.status);
            }
            buffer.extend_from_slice(&out.stdout);
        }
        Err(e) => {
            // grandchild `exec` failed → die "debconf: exec
            // apt-extracttemplates failed: $!" (exits $!), then the
            // batch-runner reports $? = errno << 8.
            let n = e.raw_os_error().unwrap_or(0);
            eprintln!(
                "debconf: exec apt-extracttemplates failed: {} at {} line 101.",
                errno_str(&e),
                SCRIPT
            );
            batch_failed_status(n << 8);
        }
    }
    if show_progress {
        *progress += collect.len();
        // sprintf("\r...%d%%", $progress*100/@debs) — %d truncates
        let pct = (*progress as f64) * 100.0 / (total_debs as f64);
        print!(
            "\r{}",
            gettext(&format!(
                "Extracting templates from packages: {}%",
                pct as i64
            ))
        );
        let _ = io::stdout().flush();
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // DEBCONF_USE_CDEBCONF → exec cdebconf variant; perl `exec`
    // failure dies with "Can't exec" + $! exit status.
    if let Ok(v) = std::env::var("DEBCONF_USE_CDEBCONF") {
        if !v.is_empty() {
            use std::os::unix::process::CommandExt;
            let err = Command::new("/usr/lib/cdebconf/dpkg-preconfigure")
                .args(&args)
                .exec();
            eprintln!(
                "Can't exec \"/usr/lib/cdebconf/dpkg-preconfigure\": {} at {} line 28.",
                errno_str(&err),
                SCRIPT
            );
        }
    }

    // Debconf::Db->load
    if let Err(e) = db::db_load() {
        eprint!("{}", e);
        return std::process::ExitCode::from(255);
    }

    let g = getopt::config_getopt_flags(USAGE, &[FlagSpec::parse("apt")], &args);
    let apt = g.extra[0];

    let mut debs: Vec<String> = g.inner.positional.clone();
    let mut have_tty = true;
    let mut tty_err = String::new();

    if apt {
        // while (<STDIN>) { chomp; push @debs, $_ if length }
        let stdin = io::stdin();
        let mut lock = stdin.lock();
        let mut buf = Vec::new();
        let _ = lock.read_to_end(&mut buf);
        for chunk in buf.split(|&b| b == b'\n') {
            let mut line = String::from_utf8_lossy(chunk).into_owned();
            perl_chomp(&mut line);
            if !line.is_empty() {
                debs.push(line);
            }
        }
        if debs.is_empty() {
            exit(0);
        }
        // $have_tty=0 unless open(STDIN,"<","/dev/tty")
        match std::fs::File::open("/dev/tty") {
            Ok(f) => {
                let _ = rustix::stdio::dup2_stdin(&f);
            }
            Err(e) => {
                have_tty = false;
                tty_err = errno_str(&e);
            }
        }
    } else if debs.is_empty() {
        eprintln!(
            "dpkg-preconfigure: {}",
            gettext("must specify some debs to preconfigure")
        );
        exit(1);
    }

    if !path_find("apt-extracttemplates") {
        warn(&[gettext(
            "delaying package configuration, since apt-utils is not installed",
        )]);
        exit(0);
    }

    let frontend = autoselect::make_frontend();
    autoselect::set_frontend(frontend.clone());

    if !have_tty && frontend.borrow().need_tty {
        eprintln!("dpkg-preconfigure: unable to re-open stdin: {}", tty_err);
        exit(0);
    }

    let tempdir = "/var/cache/debconf/tmp.ci";
    remove_tree(tempdir);
    make_path(tempdir);

    // ---- batch extraction (perl forks a child; we run batches
    // sequentially capturing stdout — same observable output order) --
    let mut buffer: Vec<u8> = Vec::new();
    {
        let command_max = 20000usize;
        let static_len = "apt-extracttemplates".len();
        let mut len = static_len;
        let mut collect: Vec<String> = Vec::new();
        let mut progress = 0usize;
        let show_progress = apt && debs.len() > 30 && io::stderr().is_terminal();

        for deb in &debs {
            len += deb.len() + 1;
            if len < command_max && collect.len() < 30 {
                collect.push(deb.clone());
            } else {
                run_batch(
                    &collect,
                    tempdir,
                    &mut buffer,
                    show_progress,
                    &mut progress,
                    debs.len(),
                );
                collect = vec![deb.clone()];
                len = static_len + deb.len() + 1;
            }
        }
        run_batch(
            &collect,
            tempdir,
            &mut buffer,
            show_progress,
            &mut progress,
            debs.len(),
        );
        if show_progress {
            println!();
        }
    }

    let text = String::from_utf8_lossy(&buffer);
    let lines: Vec<&str> = text.lines().collect();
    if apt && !lines.is_empty() {
        print!("{}", gettext("Preconfiguring packages ...\n"));
        let _ = io::stdout().flush();
    }

    // pass 1: load templates
    for line in &lines {
        let f = perl_split_ws(line);
        let package = f.first().map(|s| s.as_str());
        let template = f.get(2).map(|s| s.as_str());
        let config = f.get(3).map(|s| s.as_str());

        if let Some(t) = template {
            if !t.is_empty() {
                // eval { Debconf::Template->load($template, $package) }
                // followed by unconditional unlink $template.
                let load_err = Template::load_file(t, package.unwrap_or("")).err();
                let _ = std::fs::remove_file(t);
                if let Some(e) = load_err {
                    // "$package ".sprintf(gettext("template parse
                    // error: %s"), $@)."\n" — $@ ends with \n.
                    eprintln!(
                        "{} {}",
                        package.unwrap_or(""),
                        gettext(&format!("template parse error: {}", e))
                    );
                    if let Some(c) = config {
                        let _ = std::fs::remove_file(c);
                    }
                    continue;
                }
            }
        }
    }

    // pass 2: run config scripts through ConfModule
    for line in &lines {
        let f = perl_split_ws(line);
        let package = f.first().map(|s| s.as_str());
        let version = f.get(1).map(|s| s.as_str());
        let config = f.get(3).map(|s| s.as_str());

        if let Some(c) = config {
            if !c.is_empty() && Path::new(c).exists() {
                sigmaos_debconf::frontend::debug(
                    "user",
                    &[gettext(&format!(
                        "preconfiguring {} ({})",
                        package.unwrap_or(""),
                        version.unwrap_or("")
                    ))],
                );
                // chmod(0755, $config) or die sprintf(...) — die
                // exits $! (errno) when set.
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mut perms = std::fs::metadata(c)
                        .map(|m| m.permissions())
                        .unwrap_or_else(|_| std::fs::Permissions::from_mode(0o644));
                    perms.set_mode(0o755);
                    if let Err(e) = std::fs::set_permissions(c, perms) {
                        eprintln!(
                            "debconf: can't chmod: {} at {} line 163.",
                            errno_str(&e),
                            SCRIPT
                        );
                        exit(e.raw_os_error().unwrap_or(255));
                    }
                }
                {
                    let mut fe = frontend.borrow_mut();
                    fe.default_title(package.unwrap_or(""));
                    fe.info_q = None;
                }
                let command = vec![
                    c.to_string(),
                    "configure".to_string(),
                    version.unwrap_or("").to_string(),
                ];
                let mut cm = autoselect::make_confmodule(&command);
                cm.owner = package.unwrap_or("").to_string();
                while cm.communicate() {}
                if cm.exitcode > 0 {
                    eprintln!(
                        "{}",
                        gettext(&format!(
                            "{} failed to preconfigure, with exit status {}",
                            package.unwrap_or(""),
                            cm.exitcode
                        ))
                    );
                }
                let _ = std::fs::remove_file(c);
            }
        }
    }

    frontend.borrow_mut().shutdown();
    db::db_save();
    remove_tree(tempdir);
    std::process::ExitCode::SUCCESS
}
