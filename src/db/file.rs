//! `Debconf::DbDriver::File` — single-file 822 database.

use super::driver::{crud, debug, Base, Cache};
use super::{format, Driver};
use std::cell::RefCell;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

pub struct FileDriver {
    pub base: Base,
    pub filename: RefCell<String>,
    pub mode: u32,
    pub cache: Cache,
    /// `$.` of the read handle (persists for warning suffixes).
    pub line_no: std::cell::Cell<u64>,
}

impl FileDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());

        // File.pm — eval "use Debconf::Format::$format" runs per driver.
        crate::frontend::eval_tick();

        let mode = match get("mode") {
            Some(m) => parse_octal(&m),
            None => 0o600,
        };
        let mut b = base;
        let mut backup_seen = false;
        for (k, v) in params {
            if k == "backup" {
                backup_seen = true;
                b.backup = v.eq_ignore_ascii_case("true");
            }
        }
        // File.pm:29 — backup defaults to 1 unless the param exists.
        if !backup_seen {
            b.backup = true;
        }

        let filename_param = get("filename").unwrap_or_default();
        if filename_param.is_empty() {
            b.error(&["No filename specified".to_string()]);
        }

        // mkdir of single-level directory part
        let mut filename = filename_param.clone();
        if let Some(slash) = filename.rfind('/') {
            let dir = &filename[..slash];
            if !dir.is_empty() && !std::path::Path::new(dir).is_dir() {
                if let Err(e) = std::fs::create_dir(dir) {
                    b.error(&[format!("mkdir {}: {}", dir, errno_str(&e))]);
                }
            }
        }

        if let Some(root) = &b.root {
            filename = format!("{}{}", root, filename);
        }
        filename = abs_path(&filename).unwrap_or(filename);

        debug(
            &format!("db {}", b.name),
            &[format!("started; filename is {}", filename)],
        );

        let path = PathBuf::from(&filename);
        if !path.exists() && !path.is_symlink() {
            b.backup = false;
            if std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(mode)
                .open(&path)
                .is_err()
            {
                b.error(&[format!("could not open {}", filename)]);
            }
        }

        // open "+<" unless readonly; failure → implicit readonly
        let mut fh_opt: Option<std::fs::File> = None;
        if !b.readonly {
            if let Ok(f) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
            {
                if !try_flock(&f) {
                    b.error(&[format!(
                        "{} is locked by another process: {}",
                        filename,
                        errno_str(&std::io::Error::last_os_error())
                    )]);
                }
                fh_opt = Some(f);
            }
        }
        if fh_opt.is_none() {
            match std::fs::File::open(&path) {
                Ok(f) => fh_opt = Some(f),
                Err(e) => {
                    b.error(&[format!("could not open {}: {}", filename, errno_str(&e))]);
                }
            }
        }

        let drv = FileDriver {
            base: b,
            filename: RefCell::new(filename),
            mode,
            cache: Cache::new(),
            line_no: std::cell::Cell::new(0),
        };

        // load all records via the write-opened handle (perl keeps _fh)
        debug(
            &format!("db {}", drv.base.name),
            &["loading database".to_string()],
        );
        if let Some(f) = fh_opt {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(&f);
            // `while (! eof $fh)` — eof is true once all input consumed.
            loop {
                if reader.fill_buf().map(|b| b.is_empty()).unwrap_or(true) {
                    break;
                }
                let mut ln = drv.line_no.get();
                let mut ctx = format::ReadCtx {
                    fh_name: "__ANONIO__",
                    line_no: &mut ln,
                };
                match format::read_record(&mut reader, &mut ctx) {
                    format::ReadResult::Record(n, e) => {
                        drv.line_no.set(ln);
                        drv.cache.insert_raw(n, Some(e));
                    }
                    format::ReadResult::None => {
                        drv.line_no.set(ln);
                        // `$this->{cache}->{$item}=$cache` with undef
                        // $item → File.pm:89 "hash element" warning,
                        // "chunk" suffix (last read was chunk-mode).
                        perl_warn_chunk("$item", "hash element", 89, "__ANONIO__", ln);
                        drv.cache.insert_raw(String::new(), None);
                    }
                }
            }
        }
        drv
    }

    /// per-item `load` — File loads everything at init, so this is a no-op.
    fn load(&self, _item: &str) {}

    /// trait-delegation helpers
    fn crud_accept(&self, item: &str, typ: Option<&str>) -> bool {
        driver::accept_with(&self.base, &|i, f| self.getfield(i, f), item, typ)
    }
}

use super::driver;

fn parse_octal(s: &str) -> u32 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x") {
        u32::from_str_radix(h, 16).unwrap_or(0)
    } else if let Some(o) = t.strip_prefix("0o") {
        u32::from_str_radix(o, 8).unwrap_or(0)
    } else {
        u32::from_str_radix(t, 8).unwrap_or(0)
    }
}

/// Cwd::abs_path — canonicalize; fall back through existing ancestors.
fn abs_path(p: &str) -> Option<String> {
    if let Ok(c) = std::fs::canonicalize(p) {
        return Some(c.to_string_lossy().into_owned());
    }
    let path = std::path::Path::new(p);
    let mut missing: Vec<String> = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if cur.exists() {
            if let Ok(c) = std::fs::canonicalize(&cur) {
                let mut s = c.to_string_lossy().into_owned();
                for m in missing.iter().rev() {
                    s.push('/');
                    s.push_str(m);
                }
                return Some(s);
            }
            return None;
        }
        {
            let name = cur.file_name()?;
            missing.push(name.to_string_lossy().into_owned());
            if !cur.pop() {
                return None;
            }
        }
    }
}

fn errno_str(e: &std::io::Error) -> String {
    let raw = e.raw_os_error().unwrap_or(0);
    let s = std::io::Error::from_raw_os_error(raw).to_string();
    s.strip_suffix(&format!(" (os error {})", raw))
        .unwrap_or(&s)
        .to_string()
}

/// flock(LOCK_EX|LOCK_NB) with EINTR retry.
fn try_flock(f: &std::fs::File) -> bool {
    use std::fs::TryLockError;
    loop {
        match f.try_lock() {
            Ok(()) => return true,
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Error(e)) => {
                if e.raw_os_error() == Some(4) {
                    continue;
                }
                return false;
            }
        }
    }
}

impl Driver for FileDriver {
    fn name(&self) -> &str {
        &self.base.name
    }
    fn uid(&self) -> u64 {
        self.base.uid
    }
    fn readonly(&self) -> bool {
        self.base.readonly
    }
    fn required(&self) -> bool {
        self.base.required
    }
    fn backup(&self) -> bool {
        self.base.backup
    }
    fn failed(&self) -> bool {
        self.base.failed.get()
    }
    fn mark_failed(&self) {
        self.base.failed.set(true);
    }
    fn accept(&self, item: &str, typ: Option<&str>) -> bool {
        self.crud_accept(item, typ)
    }
    fn ispassword(&self, item: &str) -> bool {
        driver::ispassword_with(&|i, f| self.getfield(i, f), item)
    }
    fn iterator(&self) -> Vec<String> {
        self.cache.defined_items()
    }
    fn exists(&self, item: &str) -> bool {
        self.cache.exists(item)
    }
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
        crud::addowner(
            &self.base,
            &self.cache,
            item,
            owner,
            typ,
            &|i, t| self.crud_accept(i, t),
            &|i| self.load(i),
        )
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        crud::removeowner(&self.base, &self.cache, item, owner, &|i| self.load(i))
    }
    fn owners(&self, item: &str) -> Vec<String> {
        crud::owners(&self.cache, item, &|i| self.load(i))
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        crud::getfield(&self.cache, item, field, &|i| self.load(i))
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        crud::setfield(&self.base, &self.cache, item, field, value, &|i| {
            self.load(i)
        })
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        crud::removefield(&self.base, &self.cache, item, field, &|i| self.load(i))
    }
    fn fields(&self, item: &str) -> Vec<String> {
        crud::fields(&self.cache, item, &|i| self.load(i))
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        crud::getflag(&self.cache, item, flag, &|i| self.load(i))
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        crud::setflag(&self.base, &self.cache, item, flag, value, &|i| {
            self.load(i)
        })
    }
    fn flags(&self, item: &str) -> Vec<String> {
        crud::flags(&self.cache, item, &|i| self.load(i))
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        crud::getvariable(&self.cache, item, var, &|i| self.load(i))
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        crud::setvariable(&self.base, &self.cache, item, var, value, &|i| self.load(i))
    }
    fn variables(&self, item: &str) -> Vec<String> {
        crud::variables(&self.cache, item, &|i| self.load(i))
    }
    fn remove(&self, _item: &str) -> Option<()> {
        None
    }
    fn shutdown(&self) {
        if self.readonly() {
            return;
        }
        let filename = self.filename.borrow().clone();
        let any_dirty = self.cache.dirty.borrow().values().any(|d| *d);
        if !any_dirty {
            debug(
                &format!("db {}", self.base.name),
                &["no database changes, not saving".to_string()],
            );
            return;
        }
        debug(
            &format!("db {}", self.base.name),
            &["saving database".to_string()],
        );
        let newpath = format!("{}-new", filename);
        let mut out = match std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(self.mode)
            .open(&newpath)
        {
            Ok(f) => f,
            Err(e) => {
                self.base
                    .error(&[format!("could not write {}: {}", newpath, errno_str(&e))]);
                return;
            }
        };
        if !try_flock(&out) {
            self.base.error(&[format!(
                "{}-new is locked by another process: {}",
                filename,
                errno_str(&std::io::Error::last_os_error())
            )]);
        }
        {
            let mut w = std::io::BufWriter::new(&mut out);
            let mut names: Vec<String> = self
                .cache
                .entries
                .borrow()
                .iter()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| k.clone())
                .collect();
            names.sort();
            for item in names {
                let entries = self.cache.entries.borrow();
                if let Some(Some(e)) = entries.get(&item) {
                    let mut ln = self.line_no.get();
                    if let Err(we) = format::write_record(&mut w, e, &item, "__ANONIO__", &mut ln) {
                        self.base.error(&[format!(
                            "could not write {}: {}",
                            newpath,
                            errno_str(&we)
                        )]);
                    }
                }
            }
        }
        use std::io::Write;
        let _ = out.flush();
        let _ = out.sync_all();
        drop(out);

        let old_exists = std::path::Path::new(&filename).exists()
            || std::path::Path::new(&filename).is_symlink();
        if old_exists && self.base.backup {
            let _ = std::fs::rename(&filename, format!("{}-old", filename));
        }
        if let Err(e) = std::fs::rename(&newpath, &filename) {
            self.base
                .error(&[format!("rename failed: {}", errno_str(&e))]);
        }
    }
}

/// perl `Use of uninitialized value $X in OP at FILE line N, <FH> chunk M.`
pub(crate) fn perl_warn_chunk(var: &str, op: &str, line: u32, fh: &str, n: u64) {
    eprintln!(
        "Use of uninitialized value {} in {} at /usr/share/perl5/Debconf/DbDriver/File.pm line {}, <{}> chunk {}.",
        var, op, line, fh, n
    );
}
