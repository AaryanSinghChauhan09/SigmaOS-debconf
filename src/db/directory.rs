//! `Debconf::DbDriver::Directory`, `DirTree`, `PackageDir` —
//! one-file-per-item database backends.

use super::driver::{crud, debug, Base, Cache};
use super::{format, Driver, Entry};
use std::cell::RefCell;
#[allow(unused_imports)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

fn errno_str(e: &std::io::Error) -> String {
    let raw = e.raw_os_error().unwrap_or(0);
    let s = std::io::Error::from_raw_os_error(raw).to_string();
    s.strip_suffix(&format!(" (os error {})", raw))
        .unwrap_or(&s)
        .to_string()
}

/// Shared init for Directory-family drivers.
pub struct DirBase {
    pub base: Base,
    pub directory: String,
    pub extension: String,
    pub format_name: String,
    pub cache: Cache,
    /// PackageDir: files already loaded.
    pub loaded: RefCell<std::collections::HashSet<String>>,
    /// `$.` per file handle label → line count.
    pub line_nos: RefCell<std::collections::HashMap<String, u64>>,
}

impl DirBase {
    fn init_dir(&mut self, params: &[(String, String)]) {
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        self.extension = get("extension").unwrap_or_default();
        self.format_name = get("format").unwrap_or_else(|| "822".to_string());
        if !params.iter().any(|(k, _)| k == "backup") {
            self.base.backup = true;
        }
        for (k, v) in params {
            if k == "backup" {
                self.base.backup = v.eq_ignore_ascii_case("true");
            }
        }
        if self.format_name.is_empty() {
            self.base.error(&["No format specified".to_string()]);
        }
        // eval "use Debconf::Format::$format" — only 822 exists
        crate::frontend::eval_tick();
        if self.format_name != "822" {
            self.base.error(&[format!(
                "Error setting up format object {}: Can't locate Debconf/Format/{}.pm in @INC",
                self.format_name, self.format_name
            )]);
        }
        let dir_param = get("directory")
            .or_else(|| get("filename"))
            .unwrap_or_default();
        if dir_param.is_empty() {
            self.base.error(&["No directory specified".to_string()]);
        }
        self.directory = dir_param;
        if let Some(root) = &self.base.root {
            self.directory = format!("{}{}", root, self.directory);
        }
        if !Path::new(&self.directory).is_dir() && !self.base.readonly {
            if let Err(e) = std::fs::create_dir(&self.directory) {
                self.base
                    .error(&[format!("mkdir {}:{}", self.directory, errno_str(&e))]);
            }
        }
        if !Path::new(&self.directory).is_dir() {
            self.base
                .error(&[format!("{} does not exist", self.directory)]);
        }
        debug(
            &format!("db {}", self.base.name),
            &[format!("started; directory is {}", self.directory)],
        );
    }

    fn item_path(&self, item: &str) -> PathBuf {
        Path::new(&self.directory).join(self.filename(item))
    }

    /// Directory::filename — perl has no filename() in Directory.pm;
    /// it uses `$item` directly (subclass hook). DirTree/PackageDir
    /// override.
    fn filename(&self, item: &str) -> String {
        item.to_string()
    }

    /// `Directory::load` — read whole file as ONE record? No: format->read
    /// returns (item, cache) pairs; Directory stores each under the
    /// FILE's item name? Actually Directory::load does
    /// `$this->cacheadd($this->{format}->read($fh))` — read returns a
    /// LIST (item, entry); cacheadd gets both. One record per file.
    fn load_item(&self, item: &str) {
        let file = self.item_path(item);
        debug(
            &format!("db {}", self.base.name),
            &[format!("loading {}", item)],
        );
        if !file.exists() {
            return;
        }
        match std::fs::File::open(&file) {
            Ok(f) => {
                use std::io::BufRead;
                let mut reader = std::io::BufReader::new(f);
                let fh_label = file.display().to_string();
                loop {
                    if reader.fill_buf().map(|b| b.is_empty()).unwrap_or(true) {
                        break;
                    }
                    let mut ln = self.line_nos.borrow().get(&fh_label).copied().unwrap_or(0);
                    let mut ctx = format::ReadCtx {
                        fh_name: "__ANONIO__",
                        line_no: &mut ln,
                    };
                    match format::read_record(&mut reader, &mut ctx) {
                        format::ReadResult::Record(n, e) => {
                            self.line_nos.borrow_mut().insert(fh_label.clone(), ln);
                            self.cache.cacheadd(&n, e);
                        }
                        format::ReadResult::None => {
                            self.line_nos.borrow_mut().insert(fh_label.clone(), ln);
                            // cacheadd(undef, undef) — Cache.pm:58 exists
                            // warns "in exists"; assignment warns
                            // "hash element" (both undef $item).
                            cacheadd_warn();
                            self.cache.cacheadd("", Entry::default());
                        }
                    }
                }
            }
            Err(e) => self
                .base
                .error(&[format!("{}: {}", file.display(), errno_str(&e))]),
        }
    }

    /// `Directory::save`.
    fn save_item(&self, item: &str, data: &Entry) {
        if !self.accept_dir(item) {
            return;
        }
        if self.base.readonly {
            return;
        }
        debug(
            &format!("db {}", self.base.name),
            &[format!("saving {}", item)],
        );
        let file = self.item_path(item);
        let file_s = file.to_string_lossy().into_owned();
        let newpath = format!("{}-new", file_s);
        let is_pw = super::driver::ispassword_with(&|i, f| self.getfield_pub(i, f), item);
        let res = if is_pw {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&newpath)
        } else {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&newpath)
        };
        let mut fh = match res {
            Ok(f) => f,
            Err(e) => {
                self.base
                    .error(&[format!("{}-new: {}", file_s, errno_str(&e))]);
                return;
            }
        };
        {
            use std::io::Write;
            let mut w = std::io::BufWriter::new(&mut fh);
            let mut ln = 0u64;
            if format::write_record(&mut w, data, item, "__ANONIO__", &mut ln).is_err() {
                self.base
                    .error(&[format!("could not write {}-new: {}", file_s, "")]);
            }
            let _ = w.flush();
        }
        let _ = fh.sync_all();
        drop(fh);
        if file.exists() && self.base.backup {
            let _ = std::fs::rename(&file, format!("{}-old", file_s));
        }
        if let Err(e) = std::fs::rename(&newpath, &file) {
            self.base
                .error(&[format!("rename failed: {}", errno_str(&e))]);
        }
    }

    /// `Directory::remove`.
    fn remove_item(&self, item: &str) -> Option<()> {
        if self.base.readonly || !self.accept_dir(item) {
            return None;
        }
        debug(
            &format!("db {}", self.base.name),
            &[format!("removing {}", item)],
        );
        let file = self.item_path(item);
        let file_s = file.to_string_lossy().into_owned();
        std::fs::remove_file(&file).ok()?;
        let old = format!("{}-old", file_s);
        if Path::new(&old).exists() {
            std::fs::remove_file(&old).ok()?;
        }
        Some(())
    }

    /// `Directory::exists` — cache hit short-circuits; else -e file.
    fn exists_item(&self, item: &str) -> bool {
        if self.cache.exists(item) {
            return true;
        }
        if matches!(self.cache.probe(item), super::driver::Probe::Absent) {
            self.load_item(item);
            if self.cache.exists(item) {
                return true;
            }
        }
        self.item_path(item).exists()
    }

    fn accept_dir(&self, item: &str) -> bool {
        // Directory::accept rejects ../ and /.. path traversal
        if item.contains("../") || item.contains("/..") {
            return false;
        }
        super::driver::accept_with(&self.base, &|i, f| self.getfield_pub(i, f), item, None)
    }

    fn getfield_pub(&self, item: &str, field: &str) -> Option<String> {
        crud::getfield(&self.cache, item, field, &|i| self.load_pub(i))
    }

    fn load_pub(&self, item: &str) {
        self.load_item(item);
    }
}

/// `Debconf::DbDriver::Directory`
pub struct DirectoryDriver {
    pub d: DirBase,
    /// lock file handle kept open
    #[allow(dead_code)]
    lock: Option<std::fs::File>,
}

impl DirectoryDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let mut d = DirBase {
            base,
            directory: String::new(),
            extension: String::new(),
            format_name: String::new(),
            cache: Cache::new(),
            loaded: RefCell::new(std::collections::HashSet::new()),
            line_nos: RefCell::new(std::collections::HashMap::new()),
        };
        d.init_dir(params);

        // lock: open ">" .lock + flock LOCK_EX|LOCK_NB
        let mut lock = None;
        if !d.base.readonly {
            let lockpath = format!("{}/.lock", d.directory);
            match std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&lockpath)
            {
                Ok(f) => {
                    use std::fs::TryLockError;
                    loop {
                        match f.try_lock() {
                            Ok(()) => {
                                lock = Some(f);
                                break;
                            }
                            Err(TryLockError::WouldBlock) => {
                                d.base.error(&[format!(
                                    "{} is locked by another process: {}",
                                    d.directory,
                                    errno_str(&std::io::Error::last_os_error())
                                )]);
                            }
                            Err(TryLockError::Error(e)) => {
                                if e.raw_os_error() == Some(4) {
                                    continue;
                                }
                                d.base.error(&[format!(
                                    "{} is locked by another process: {}",
                                    d.directory,
                                    errno_str(&e)
                                )]);
                            }
                        }
                    }
                }
                Err(e) => {
                    d.base
                        .error(&[format!("could not lock {}: {}", d.directory, errno_str(&e))])
                }
            }
        }
        DirectoryDriver { d, lock }
    }
}

macro_rules! dir_driver_impl {
    ($t:ty) => {
        impl Driver for $t {
            fn name(&self) -> &str {
                &self.d.base.name
            }
            fn uid(&self) -> u64 {
                self.d.base.uid
            }
            fn readonly(&self) -> bool {
                self.d.base.readonly
            }
            fn required(&self) -> bool {
                self.d.base.required
            }
            fn backup(&self) -> bool {
                self.d.base.backup
            }
            fn failed(&self) -> bool {
                self.d.base.failed.get()
            }
            fn mark_failed(&self) {
                self.d.base.failed.set(true);
            }
            fn accept(&self, item: &str, _typ: Option<&str>) -> bool {
                self.d.accept_dir(item)
            }
            fn ispassword(&self, item: &str) -> bool {
                super::driver::ispassword_with(&|i, f| self.d.getfield_pub(i, f), item)
            }
            fn iterator(&self) -> Vec<String> {
                self.d.cache.defined_items()
            }
            fn exists(&self, item: &str) -> bool {
                self.d.exists_item(item)
            }
            fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
                crud::addowner(
                    &self.d.base,
                    &self.d.cache,
                    item,
                    owner,
                    typ,
                    &|i, t| {
                        self.d.accept_dir(i) && {
                            // accept() already consulted type? Directory::
                            // accept ignores typ param mostly; use base accept
                            super::driver::accept_with(
                                &self.d.base,
                                &|a, f| self.d.getfield_pub(a, f),
                                i,
                                t,
                            )
                        }
                    },
                    &|i| self.d.load_pub(i),
                )
            }
            fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
                crud::removeowner(&self.d.base, &self.d.cache, item, owner, &|i| {
                    self.d.load_pub(i)
                })
            }
            fn owners(&self, item: &str) -> Vec<String> {
                crud::owners(&self.d.cache, item, &|i| self.d.load_pub(i))
            }
            fn getfield(&self, item: &str, field: &str) -> Option<String> {
                crud::getfield(&self.d.cache, item, field, &|i| self.d.load_pub(i))
            }
            fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
                crud::setfield(&self.d.base, &self.d.cache, item, field, value, &|i| {
                    self.d.load_pub(i)
                })
            }
            fn removefield(&self, item: &str, field: &str) -> Option<()> {
                crud::removefield(&self.d.base, &self.d.cache, item, field, &|i| {
                    self.d.load_pub(i)
                })
            }
            fn fields(&self, item: &str) -> Vec<String> {
                crud::fields(&self.d.cache, item, &|i| self.d.load_pub(i))
            }
            fn getflag(&self, item: &str, flag: &str) -> Option<String> {
                crud::getflag(&self.d.cache, item, flag, &|i| self.d.load_pub(i))
            }
            fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
                crud::setflag(&self.d.base, &self.d.cache, item, flag, value, &|i| {
                    self.d.load_pub(i)
                })
            }
            fn flags(&self, item: &str) -> Vec<String> {
                crud::flags(&self.d.cache, item, &|i| self.d.load_pub(i))
            }
            fn getvariable(&self, item: &str, var: &str) -> Option<String> {
                crud::getvariable(&self.d.cache, item, var, &|i| self.d.load_pub(i))
            }
            fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
                crud::setvariable(&self.d.base, &self.d.cache, item, var, value, &|i| {
                    self.d.load_pub(i)
                })
            }
            fn variables(&self, item: &str) -> Vec<String> {
                crud::variables(&self.d.cache, item, &|i| self.d.load_pub(i))
            }
            fn remove(&self, item: &str) -> Option<()> {
                self.d.remove_item(item)
            }
            fn shutdown(&self) {
                if self.d.base.readonly {
                    return;
                }
                // Cache::shutdown — remove deleted markers, save dirty.
                let items: Vec<(String, Option<Entry>, bool)> = self
                    .d
                    .cache
                    .entries
                    .borrow()
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            v.clone(),
                            *self.d.cache.dirty.borrow().get(k).unwrap_or(&false),
                        )
                    })
                    .collect();
                for (item, entry, dirty) in items {
                    if entry.is_none() {
                        let _ = self.d.remove_item(&item);
                        self.d.cache.entries.borrow_mut().remove(&item);
                    } else if dirty {
                        self.d.save_item(&item, entry.as_ref().unwrap());
                        self.d.cache.dirty.borrow_mut().insert(item, false);
                    }
                }
            }
        }
    };
}

dir_driver_impl!(DirectoryDriver);

/// `Debconf::DbDriver::DirTree` — Directory with `.dat` extension,
/// recursive mkdir on save, `..` stripping, recursive iterator.
pub struct DirTreeDriver {
    pub d: DirBase,
    #[allow(dead_code)]
    lock: Option<std::fs::File>,
}

impl DirTreeDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let mut params2: Vec<(String, String)> = params.to_vec();
        // DirTree::init defaults extension to .dat when unset/empty
        let has_ext = params2
            .iter()
            .any(|(k, v)| k == "extension" && !v.is_empty());
        if !has_ext {
            params2.retain(|(k, _)| k != "extension");
            params2.push(("extension".to_string(), ".dat".to_string()));
        }
        let base = Base::new(&params2);
        let mut d = DirBase {
            base,
            directory: String::new(),
            extension: String::new(),
            format_name: String::new(),
            cache: Cache::new(),
            loaded: RefCell::new(std::collections::HashSet::new()),
            line_nos: RefCell::new(std::collections::HashMap::new()),
        };
        // init_dir reads extension param itself
        d.init_dir(&params2);
        d.extension = ".dat".to_string();

        let mut lock = None;
        if !d.base.readonly {
            let lockpath = format!("{}/.lock", d.directory);
            if let Ok(f) = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&lockpath)
            {
                use std::fs::TryLockError;
                loop {
                    match f.try_lock() {
                        Ok(()) => {
                            lock = Some(f);
                            break;
                        }
                        Err(TryLockError::WouldBlock) => {
                            d.base.error(&[format!(
                                "{} is locked by another process: {}",
                                d.directory,
                                errno_str(&std::io::Error::last_os_error())
                            )]);
                        }
                        Err(TryLockError::Error(e)) => {
                            if e.raw_os_error() == Some(4) {
                                continue;
                            }
                            d.base.error(&[format!(
                                "{} is locked by another process: {}",
                                d.directory,
                                errno_str(&e)
                            )]);
                        }
                    }
                }
            }
        }
        DirTreeDriver { d, lock }
    }

    fn filename_of(&self, item: &str) -> String {
        // `$item =~ s/\.\.//g; return $item.$this->{extension}`
        let stripped: String = item.chars().filter(|_| true).collect();
        let mut out = String::new();
        let mut chars = stripped.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '.' && chars.peek() == Some(&'.') {
                chars.next();
                continue;
            }
            out.push(c);
        }
        format!("{}{}", out, self.d.extension)
    }

    fn save_tree(&self, item: &str, data: &Entry) {
        if !self.d.accept_dir(item) || self.d.base.readonly {
            return;
        }
        // mkdir -p of dirname(filename(item))
        let fname = self.filename_of(item);
        let mut base = self.d.directory.clone();
        let parts: Vec<&str> = fname.split('/').collect();
        for p in &parts[..parts.len().saturating_sub(1)] {
            base.push('/');
            base.push_str(p);
            if !Path::new(&base).is_dir() {
                if let Err(e) = std::fs::create_dir(&base) {
                    self.d
                        .base
                        .error(&[format!("mkdir {}: {}", base, errno_str(&e))]);
                }
            }
        }
        // Directory::save with the tree filename
        let file = Path::new(&self.d.directory).join(&fname);
        let file_s = file.to_string_lossy().into_owned();
        let newpath = format!("{}-new", file_s);
        let is_pw = super::driver::ispassword_with(&|i, f| self.d.getfield_pub(i, f), item);
        let res = if is_pw {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&newpath)
        } else {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&newpath)
        };
        let mut fh = match res {
            Ok(f) => f,
            Err(e) => {
                self.d
                    .base
                    .error(&[format!("{}-new: {}", file_s, errno_str(&e))]);
                return;
            }
        };
        {
            use std::io::Write;
            let mut w = std::io::BufWriter::new(&mut fh);
            let mut ln = 0u64;
            if format::write_record(&mut w, data, item, "__ANONIO__", &mut ln).is_err() {
                self.d
                    .base
                    .error(&[format!("could not write {}-new: {}", file_s, "")]);
            }
            let _ = w.flush();
        }
        let _ = fh.sync_all();
        drop(fh);
        if file.exists() && self.d.base.backup {
            let _ = std::fs::rename(&file, format!("{}-old", file_s));
        }
        if let Err(e) = std::fs::rename(&newpath, &file) {
            self.d
                .base
                .error(&[format!("rename failed: {}", errno_str(&e))]);
        }
    }
}

/// recursive iterator over the directory tree, `.dat` files only.
fn tree_items(dir: &Path, prefix: &str, ext: &str, out: &mut Vec<String>) {
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return,
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".lock" || name.ends_with("-old") {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            if name != "." && name != ".." {
                tree_items(&p, &format!("{}{}", prefix, name), ext, out);
            }
            continue;
        }
        if !name.ends_with(ext) {
            continue;
        }
        let stem = &name[..name.len() - ext.len()];
        out.push(format!("{}{}", prefix, stem));
    }
}

impl Driver for DirTreeDriver {
    fn name(&self) -> &str {
        &self.d.base.name
    }
    fn uid(&self) -> u64 {
        self.d.base.uid
    }
    fn readonly(&self) -> bool {
        self.d.base.readonly
    }
    fn required(&self) -> bool {
        self.d.base.required
    }
    fn backup(&self) -> bool {
        self.d.base.backup
    }
    fn failed(&self) -> bool {
        self.d.base.failed.get()
    }
    fn mark_failed(&self) {
        self.d.base.failed.set(true);
    }
    fn accept(&self, item: &str, _typ: Option<&str>) -> bool {
        // DirTree::filename strips `..`; accept uses Directory's check on
        // the raw item
        self.d.accept_dir(item)
    }
    fn ispassword(&self, item: &str) -> bool {
        super::driver::ispassword_with(&|i, f| self.d.getfield_pub(i, f), item)
    }
    fn iterator(&self) -> Vec<String> {
        let mut items = self.d.cache.defined_items();
        // union with on-disk tree items not yet cached
        let mut disk = Vec::new();
        tree_items(
            Path::new(&self.d.directory),
            "",
            &self.d.extension,
            &mut disk,
        );
        // perl pushes disk items through cacheadd (loads them)
        for it in disk {
            if !items.contains(&it) {
                self.d.load_pub(&it);
                if self.d.cache.exists(&it) {
                    items.push(it);
                }
            }
        }
        items.sort();
        items
    }
    fn exists(&self, item: &str) -> bool {
        // filename strips .. then checks file
        let fname = self.filename_of(item);
        let p = Path::new(&self.d.directory).join(&fname);
        if self.d.cache.exists(item) {
            return true;
        }
        if matches!(self.d.cache.probe(item), super::driver::Probe::Absent) {
            self.d.load_pub(item);
            if self.d.cache.exists(item) {
                return true;
            }
        }
        p.exists()
    }
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
        crud::addowner(
            &self.d.base,
            &self.d.cache,
            item,
            owner,
            typ,
            &|i, t| {
                super::driver::accept_with(&self.d.base, &|a, f| self.d.getfield_pub(a, f), i, t)
            },
            &|i| self.d.load_pub(i),
        )
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        crud::removeowner(&self.d.base, &self.d.cache, item, owner, &|i| {
            self.d.load_pub(i)
        })
    }
    fn owners(&self, item: &str) -> Vec<String> {
        crud::owners(&self.d.cache, item, &|i| self.d.load_pub(i))
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        crud::getfield(&self.d.cache, item, field, &|i| self.d.load_pub(i))
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        crud::setfield(&self.d.base, &self.d.cache, item, field, value, &|i| {
            self.d.load_pub(i)
        })
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        crud::removefield(&self.d.base, &self.d.cache, item, field, &|i| {
            self.d.load_pub(i)
        })
    }
    fn fields(&self, item: &str) -> Vec<String> {
        crud::fields(&self.d.cache, item, &|i| self.d.load_pub(i))
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        crud::getflag(&self.d.cache, item, flag, &|i| self.d.load_pub(i))
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        crud::setflag(&self.d.base, &self.d.cache, item, flag, value, &|i| {
            self.d.load_pub(i)
        })
    }
    fn flags(&self, item: &str) -> Vec<String> {
        crud::flags(&self.d.cache, item, &|i| self.d.load_pub(i))
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        crud::getvariable(&self.d.cache, item, var, &|i| self.d.load_pub(i))
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        crud::setvariable(&self.d.base, &self.d.cache, item, var, value, &|i| {
            self.d.load_pub(i)
        })
    }
    fn variables(&self, item: &str) -> Vec<String> {
        crud::variables(&self.d.cache, item, &|i| self.d.load_pub(i))
    }
    fn remove(&self, item: &str) -> Option<()> {
        if self.d.base.readonly || !self.d.accept_dir(item) {
            return None;
        }
        debug(
            &format!("db {}", self.d.base.name),
            &[format!("removing {}", item)],
        );
        let fname = self.filename_of(item);
        let file = Path::new(&self.d.directory).join(&fname);
        let file_s = file.to_string_lossy().into_owned();
        std::fs::remove_file(&file).ok()?;
        let old = format!("{}-old", file_s);
        if Path::new(&old).exists() {
            std::fs::remove_file(&old).ok()?;
        }
        // rmdir empty parents
        let mut dir = fname.clone();
        while let Some(idx) = dir.rfind('/') {
            dir.truncate(idx);
            if dir.is_empty() {
                break;
            }
            let _ = std::fs::remove_dir(Path::new(&self.d.directory).join(&dir));
        }
        Some(())
    }
    fn shutdown(&self) {
        if self.d.base.readonly {
            return;
        }
        let items: Vec<(String, Option<Entry>, bool)> = self
            .d
            .cache
            .entries
            .borrow()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.clone(),
                    *self.d.cache.dirty.borrow().get(k).unwrap_or(&false),
                )
            })
            .collect();
        for (item, entry, dirty) in items {
            if entry.is_none() {
                let _ = Driver::remove(self, &item);
                self.d.cache.entries.borrow_mut().remove(&item);
            } else if dirty {
                if let Some(e) = &entry {
                    self.save_tree(&item, e);
                }
                self.d.cache.dirty.borrow_mut().insert(item, false);
            }
        }
    }
}

/// `Debconf::DbDriver::PackageDir` — directory of `<pkg><ext>` files,
/// each holding records `pkg/question`; filename() = first path
/// component + extension.
pub struct PackageDirDriver {
    pub d: DirBase,
    pub mode: u32,
    #[allow(dead_code)]
    lock: Option<std::fs::File>,
}

impl PackageDirDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let mode = match get("mode") {
            Some(m) => {
                let t = m.trim();
                if let Some(h) = t.strip_prefix("0x") {
                    u32::from_str_radix(h, 16).unwrap_or(0)
                } else if let Some(o) = t.strip_prefix("0o") {
                    u32::from_str_radix(o, 8).unwrap_or(0)
                } else {
                    u32::from_str_radix(t, 8).unwrap_or(0)
                }
            }
            None => 0o600,
        };
        let base = Base::new(params);
        let mut d = DirBase {
            base,
            directory: String::new(),
            extension: String::new(),
            format_name: String::new(),
            cache: Cache::new(),
            loaded: RefCell::new(std::collections::HashSet::new()),
            line_nos: RefCell::new(std::collections::HashMap::new()),
        };
        d.init_dir(params);

        let mut lock = None;
        if !d.base.readonly {
            let lockpath = format!("{}/.lock", d.directory);
            if let Ok(f) = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&lockpath)
            {
                use std::fs::TryLockError;
                loop {
                    match f.try_lock() {
                        Ok(()) => {
                            lock = Some(f);
                            break;
                        }
                        Err(TryLockError::WouldBlock) => {
                            d.base.error(&[format!(
                                "{} is locked by another process: {}",
                                d.directory,
                                errno_str(&std::io::Error::last_os_error())
                            )]);
                        }
                        Err(TryLockError::Error(e)) => {
                            if e.raw_os_error() == Some(4) {
                                continue;
                            }
                            d.base.error(&[format!(
                                "{} is locked by another process: {}",
                                d.directory,
                                errno_str(&e)
                            )]);
                        }
                    }
                }
            }
        }
        PackageDirDriver { d, mode, lock }
    }

    /// PackageDir::filename — first component + extension.
    fn filename_of(&self, item: &str) -> String {
        // m!^([^/]+)(?:/|$)!
        let first = item.split('/').next().unwrap_or("");
        if first.is_empty() && !item.is_empty() {
            // item starting with / → first component empty → perl
            // captures "" → filename = ".ext"? m!^([^/]+)! requires
            // ≥1 non-slash char; a leading '/' fails the match → error.
        }
        if item.starts_with('/') || item.is_empty() {
            self.d
                .base
                .error(&[format!("failed parsing item name \"{}\"\n", item)]);
        }
        format!("{}{}", first, self.d.extension)
    }

    /// loadfile — read ALL records from file into cache.
    fn load_file(&self, file: &str) {
        if !self.d.loaded.borrow_mut().insert(file.to_string()) {
            return;
        }
        debug(
            &format!("db {}", self.d.base.name),
            &[format!("loading {}", file)],
        );
        if !Path::new(file).exists() {
            return;
        }
        match std::fs::File::open(file) {
            Ok(f) => {
                use std::io::BufRead;
                let mut reader = std::io::BufReader::new(f);
                let fh_label = file.to_string();
                loop {
                    if reader.fill_buf().map(|b| b.is_empty()).unwrap_or(true) {
                        break;
                    }
                    let mut ln = self
                        .d
                        .line_nos
                        .borrow()
                        .get(&fh_label)
                        .copied()
                        .unwrap_or(0);
                    let mut ctx = format::ReadCtx {
                        fh_name: "__ANONIO__",
                        line_no: &mut ln,
                    };
                    match format::read_record(&mut reader, &mut ctx) {
                        format::ReadResult::Record(n, e) => {
                            self.d.line_nos.borrow_mut().insert(fh_label.clone(), ln);
                            self.d.cache.cacheadd(&n, e);
                        }
                        format::ReadResult::None => {
                            self.d.line_nos.borrow_mut().insert(fh_label.clone(), ln);
                            self.d.cache.cacheadd("", Entry::default());
                        }
                    }
                }
            }
            Err(e) => self.d.base.error(&[format!("{}: {}", file, errno_str(&e))]),
        }
    }

    fn load_item(&self, item: &str) {
        let file = format!("{}/{}", self.d.directory, self.filename_of(item));
        self.load_file(&file);
    }
}

impl Driver for PackageDirDriver {
    fn name(&self) -> &str {
        &self.d.base.name
    }
    fn uid(&self) -> u64 {
        self.d.base.uid
    }
    fn readonly(&self) -> bool {
        self.d.base.readonly
    }
    fn required(&self) -> bool {
        self.d.base.required
    }
    fn backup(&self) -> bool {
        self.d.base.backup
    }
    fn failed(&self) -> bool {
        self.d.base.failed.get()
    }
    fn mark_failed(&self) {
        self.d.base.failed.set(true);
    }
    fn accept(&self, item: &str, _typ: Option<&str>) -> bool {
        self.d.accept_dir(item)
    }
    fn ispassword(&self, item: &str) -> bool {
        super::driver::ispassword_with(
            &|i, f| crud::getfield(&self.d.cache, i, f, &|x| self.load_item(x)),
            item,
        )
    }
    fn iterator(&self) -> Vec<String> {
        // loadfile every matching regular file, then Cache::iterator
        let dir = Path::new(&self.d.directory);
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !self.d.extension.is_empty() && !name.contains(&self.d.extension) {
                    continue;
                }
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                if name == ".lock" || name.ends_with("-old") {
                    continue;
                }
                self.load_file(&p.to_string_lossy());
            }
        }
        self.d.cache.defined_items()
    }
    fn exists(&self, item: &str) -> bool {
        if self.d.cache.exists(item) {
            return true;
        }
        let file = format!("{}/{}", self.d.directory, self.filename_of(item));
        if !Path::new(&file).exists() {
            return false;
        }
        self.load_item(item);
        self.d.cache.exists(item)
    }
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
        crud::addowner(
            &self.d.base,
            &self.d.cache,
            item,
            owner,
            typ,
            &|i, t| {
                super::driver::accept_with(
                    &self.d.base,
                    &|a, f| crud::getfield(&self.d.cache, a, f, &|x| self.load_item(x)),
                    i,
                    t,
                )
            },
            &|i| self.load_item(i),
        )
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        crud::removeowner(&self.d.base, &self.d.cache, item, owner, &|i| {
            self.load_item(i)
        })
    }
    fn owners(&self, item: &str) -> Vec<String> {
        crud::owners(&self.d.cache, item, &|i| self.load_item(i))
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        crud::getfield(&self.d.cache, item, field, &|i| self.load_item(i))
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        crud::setfield(&self.d.base, &self.d.cache, item, field, value, &|i| {
            self.load_item(i)
        })
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        crud::removefield(&self.d.base, &self.d.cache, item, field, &|i| {
            self.load_item(i)
        })
    }
    fn fields(&self, item: &str) -> Vec<String> {
        crud::fields(&self.d.cache, item, &|i| self.load_item(i))
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        crud::getflag(&self.d.cache, item, flag, &|i| self.load_item(i))
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        crud::setflag(&self.d.base, &self.d.cache, item, flag, value, &|i| {
            self.load_item(i)
        })
    }
    fn flags(&self, item: &str) -> Vec<String> {
        crud::flags(&self.d.cache, item, &|i| self.load_item(i))
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        crud::getvariable(&self.d.cache, item, var, &|i| self.load_item(i))
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        crud::setvariable(&self.d.base, &self.d.cache, item, var, value, &|i| {
            self.load_item(i)
        })
    }
    fn variables(&self, item: &str) -> Vec<String> {
        crud::variables(&self.d.cache, item, &|i| self.load_item(i))
    }
    fn remove(&self, _item: &str) -> Option<()> {
        // PackageDir has no remove override — Cache::shutdown handles
        // deletions via file rewrite; returns undef → ret undef.
        None
    }
    fn shutdown(&self) {
        if self.d.base.readonly {
            return;
        }
        // group cache items by file
        let mut files: std::collections::BTreeMap<String, Vec<(String, Option<Entry>, bool)>> =
            std::collections::BTreeMap::new();
        let items: Vec<(String, Option<Entry>, bool)> = self
            .d
            .cache
            .entries
            .borrow()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.clone(),
                    *self.d.cache.dirty.borrow().get(k).unwrap_or(&false),
                )
            })
            .collect();
        for (item, entry, dirty) in items {
            let file = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.filename_of(&item)
            })) {
                Ok(f) => f,
                Err(_) => continue,
            };
            files.entry(file).or_default().push((item, entry, dirty));
        }
        for (file, recs) in files {
            let has_content = recs.iter().any(|(_, e, _)| e.is_some());
            let all_killed = recs.iter().all(|(_, e, _)| e.is_none());
            let dirty_count = recs.iter().filter(|(_, _, d)| *d).count();
            let filename = format!("{}/{}", self.d.directory, file);
            if !has_content && all_killed {
                debug(
                    &format!("db {}", self.d.base.name),
                    &[format!("removing {}", file)],
                );
                let _ = std::fs::remove_file(&filename);
                let _ = std::fs::remove_file(format!("{}-old", filename));
                for (item, _, _) in &recs {
                    self.d.cache.entries.borrow_mut().remove(item);
                }
            } else if dirty_count > 0 {
                debug(
                    &format!("db {}", self.d.base.name),
                    &[format!("saving {}", file)],
                );
                let newpath = format!("{}-new", filename);
                let mut fh = match std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(self.mode)
                    .open(&newpath)
                {
                    Ok(f) => f,
                    Err(e) => {
                        self.d.base.error(&[format!(
                            "could not write {}-new: {}",
                            filename,
                            errno_str(&e)
                        )]);
                        continue;
                    }
                };
                {
                    use std::io::Write;
                    let mut w = std::io::BufWriter::new(&mut fh);
                    for (item, entry, _) in &recs {
                        if let Some(e) = entry {
                            let mut ln = 0u64;
                            let _ = format::write_record(&mut w, e, item, "__ANONIO__", &mut ln);
                        }
                    }
                    let _ = w.flush();
                }
                let _ = fh.sync_all();
                drop(fh);
                if Path::new(&filename).exists() && self.d.base.backup {
                    let _ = std::fs::rename(&filename, format!("{}-old", filename));
                }
                if let Err(e) = std::fs::rename(&newpath, &filename) {
                    self.d
                        .base
                        .error(&[format!("rename failed: {}", errno_str(&e))]);
                }
                for (item, _, _) in &recs {
                    self.d.cache.dirty.borrow_mut().insert(item.clone(), false);
                }
            }
        }
    }
}

/// Cache.pm cacheadd() undef-$item warnings (lines 58/60).
fn cacheadd_warn() {
    eprintln!(
        "Use of uninitialized value $item in exists at /usr/share/perl5/Debconf/DbDriver/Cache.pm line 58."
    );
    eprintln!(
        "Use of uninitialized value $item in hash element at /usr/share/perl5/Debconf/DbDriver/Cache.pm line 60."
    );
}
