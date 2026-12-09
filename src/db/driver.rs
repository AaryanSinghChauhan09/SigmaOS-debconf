//! `Debconf::DbDriver` base + `Debconf::Db->makedriver` dispatch and
//! `Debconf::Log` debug/warn output.
//!
//! The `Driver` trait gives default implementations for the whole
//! `Debconf::DbDriver::Cache` CRUD surface; concrete drivers override
//! `load_item`/`save_item`/`remove_item`/`iterator_items`/`exists`/
//! `shutdown`/`init`-specifics.

use super::{template, Driver, Entry};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// `Debconf::Log::debug($type, @args)` — gated by DEBCONF_DEBUG config.
pub fn debug(typ: &str, args: &[String]) {
    let dbg = crate::db::config::debug_value();
    if !dbg.is_empty() && regex_is_match(&dbg, typ) {
        let mut msg = format!("debconf ({}): ", typ);
        msg.push_str(&args.join(" "));
        msg.push('\n');
        let _ = std::io::Write::write_all(&mut std::io::stderr(), msg.as_bytes());
    }
}

/// `Debconf::Log::warn` — `debconf: args` unless nowarnings=yes.
pub fn warn(args: &[String]) {
    if crate::db::config::nowarnings_value() != "yes" {
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            format!("debconf: {}\n", args.join(" ")).as_bytes(),
        );
    }
}

/// perl `$str =~ /$pat/` — the pattern side is a config-provided regex
/// used with /i in accept_type etc. Here `haystack` is the subject and
/// `pattern` the qr//i source.
pub fn regex_is_match(haystack: &str, pattern: &str) -> bool {
    match regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
    {
        Ok(re) => re.is_match(haystack),
        Err(_) => haystack
            .to_ascii_lowercase()
            .contains(&pattern.to_ascii_lowercase()),
    }
}

/// Shared base fields of every DbDriver object.
pub struct Base {
    pub name: String,
    pub uid: u64,
    pub readonly: bool,
    pub required: bool,
    pub backup: bool,
    pub failed: std::cell::Cell<bool>,
    pub accept_type: Option<regex::Regex>,
    pub reject_type: Option<regex::Regex>,
    pub accept_name: Option<regex::Regex>,
    pub reject_name: Option<regex::Regex>,
    pub root: Option<String>,
}

impl Base {
    pub fn new(params: &[(String, String)]) -> Self {
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let mut b = Base {
            name: get("name").unwrap_or_else(|| "(unknown)".to_string()),
            uid: super::next_uid(),
            readonly: false,
            required: true,
            backup: false,
            failed: std::cell::Cell::new(false),
            accept_type: None,
            reject_type: None,
            accept_name: None,
            reject_name: None,
            root: get("root"),
        };
        for (k, v) in params {
            match k.as_str() {
                "readonly" | "required" | "backup" => {
                    let val = v.eq_ignore_ascii_case("true");
                    match k.as_str() {
                        "readonly" => b.readonly = val,
                        "required" => b.required = val,
                        _ => b.backup = val,
                    }
                }
                "accept_type" | "reject_type" | "accept_name" | "reject_name" => {
                    let re = regex::RegexBuilder::new(v)
                        .case_insensitive(true)
                        .build()
                        .unwrap_or_else(|_| regex::Regex::new(&regex::escape(v)).unwrap());
                    match k.as_str() {
                        "accept_type" => b.accept_type = Some(re),
                        "reject_type" => b.reject_type = Some(re),
                        "accept_name" => b.accept_name = Some(re),
                        _ => b.reject_name = Some(re),
                    }
                }
                _ => {}
            }
        }
        b
    }

    /// `DbDriver::error` — warn + exit 1 when required, warn otherwise.
    pub fn error(&self, args: &[String]) {
        if self.required {
            let mut v = vec![format!("DbDriver \"{}\":", self.name)];
            v.extend(args.iter().cloned());
            warn(&v);
            std::process::exit(1);
        } else {
            let mut v = vec![format!("DbDriver \"{}\" warning:", self.name)];
            v.extend(args.iter().cloned());
            warn(&v);
        }
    }
}

/// `Debconf::Db->makedriver` type dispatch — constructs the concrete
/// driver; `init` runs inside `new` and may `error()` → exit 1.
pub fn make_driver(typ: &str, params: &[(String, String)]) -> Result<Rc<dyn Driver>, String> {
    let drv: Rc<dyn Driver> = match typ {
        "File" => Rc::new(super::file::FileDriver::new(params)),
        "Directory" => Rc::new(super::directory::DirectoryDriver::new(params)),
        "DirTree" => Rc::new(super::directory::DirTreeDriver::new(params)),
        "PackageDir" => Rc::new(super::directory::PackageDirDriver::new(params)),
        "Pipe" => Rc::new(super::composite::PipeDriver::new(params)),
        "Stack" => Rc::new(super::composite::StackDriver::new(params)),
        "Copy" => Rc::new(super::composite::CopyDriver::new(params)),
        "Backup" => Rc::new(super::composite::BackupDriver::new(params)),
        "Debug" => Rc::new(super::composite::DebugDriver::new(params)),
        "LDAP" => Rc::new(super::composite::LdapDriver::new(params)),
        other => {
            return Err(format!(
                "Can't locate Debconf/DbDriver/{}.pm in @INC (you may need to install the {} package)\n\
                 @INC contains: /usr/local/lib/site_perl /usr/lib/x86_64-linux-gnu/perl-base /usr/lib/x86_64-linux-gnu/perl/5.40 /usr/share/perl/5.40 /usr/local/lib/site_perl",
                other, other
            ))
        }
    };
    Ok(drv)
}

/// The `accept` implementation shared by cache drivers — needs the
/// driver's own `getfield` for the template-type lookup.
pub fn accept_with<F>(base: &Base, getfield: &F, item: &str, typ: Option<&str>) -> bool
where
    F: Fn(&str, &str) -> Option<String>,
{
    if base.failed.get() {
        return false;
    }
    if let Some(re) = &base.accept_name {
        if !re.is_match(item) {
            return false;
        }
    }
    if let Some(re) = &base.reject_name {
        if re.is_match(item) {
            return false;
        }
    }
    if base.accept_type.is_some() || base.reject_type.is_some() {
        let t = match typ {
            Some(t) if !t.is_empty() => t.to_string(),
            _ => {
                // Template->get($this->getfield($name,'template')) —
                // undef propagates (with warnings); `return 1 unless
                // $template` accepts the item when no template object.
                let tpl = getfield(item, "template");
                match template::Template::get_opt(tpl.as_deref()) {
                    None => return true,
                    Some(t) => t.field("type").unwrap_or_default(),
                }
            }
        };
        if let Some(re) = &base.accept_type {
            if !re.is_match(&t) {
                return false;
            }
        }
        if let Some(re) = &base.reject_type {
            if re.is_match(&t) {
                return false;
            }
        }
    }
    true
}

/// `ispassword` shared implementation.
pub fn ispassword_with<F>(getfield: &F, item: &str) -> bool
where
    F: Fn(&str, &str) -> Option<String>,
{
    let template_name = match getfield(item, "template") {
        Some(t) => t,
        None => return false,
    };
    match template::Template::get(&template_name) {
        Some(t) => t.field("type").as_deref() == Some("password"),
        None => false,
    }
}

/// Shared cache state for Cache-derived drivers.
pub struct Cache {
    /// item -> entry; `None` value = deleted marker (key still exists).
    pub entries: RefCell<HashMap<String, Option<Entry>>>,
    pub dirty: RefCell<HashMap<String, bool>>,
    /// item -> true once lazy `load($item)` ran.
    pub loaded: RefCell<HashMap<String, bool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Absent,
    Deleted,
    Present,
}

impl Cache {
    pub fn new() -> Self {
        Cache {
            entries: RefCell::new(HashMap::new()),
            dirty: RefCell::new(HashMap::new()),
            loaded: RefCell::new(HashMap::new()),
        }
    }

    pub fn probe(&self, item: &str) -> Probe {
        match self.entries.borrow().get(item) {
            Some(Some(_)) => Probe::Present,
            Some(None) => Probe::Deleted,
            None => Probe::Absent,
        }
    }

    /// `Cache::exists` — truthy only for a defined entry.
    pub fn exists(&self, item: &str) -> bool {
        matches!(self.probe(item), Probe::Present)
    }

    /// `Cache::cached` — perl loads via `$this->load($item)` when the key
    /// is absent, then returns the value (undef for markers).
    pub fn cached<F>(&self, item: &str, load_fn: F) -> Option<Entry>
    where
        F: FnOnce(&str),
    {
        if !self.entries.borrow().contains_key(item) {
            debug("db ?", &[format!("cache miss on {}", item)]);
            load_fn(item);
        }
        self.entries.borrow().get(item).cloned().flatten()
    }

    pub fn cacheadd(&self, item: &str, entry: Entry) {
        let mut e = self.entries.borrow_mut();
        if e.contains_key(item) {
            return;
        }
        e.insert(item.to_string(), Some(entry));
        self.dirty.borrow_mut().insert(item.to_string(), false);
    }

    pub fn insert_raw(&self, item: String, entry: Option<Entry>) {
        self.entries.borrow_mut().insert(item, entry);
    }

    /// Sorted keys of defined entries (perl `keys %{}` filtered by
    /// defined — order is hash-random upstream; sorted is deterministic).
    pub fn defined_items(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .entries
            .borrow()
            .iter()
            .filter(|(_, e)| e.is_some())
            .map(|(k, _)| k.clone())
            .collect();
        v.sort();
        v
    }
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

thread_local! {
    /// Set when a Stack `_change` forwards an undef value — the
    /// concrete driver's `set` then stores an undef field (perl
    /// passes the undef through untouched).
    pub static PENDING_UNDEF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Default CRUD implementations shared by cache-backed drivers —
/// implemented as free functions taking (&Base, &Cache, load_fn).
pub mod crud {
    use super::{debug, Cache, Probe};
    use crate::db::driver::Base;
    use crate::db::template;
    use crate::db::Entry;
    use std::rc::Rc;

    /// `Cache::cached` wrapper used by every CRUD op.
    pub fn cached<F>(base: &Base, cache: &Cache, item: &str, load: F) -> Option<Entry>
    where
        F: FnOnce(&str),
    {
        let _ = base;
        cache.cached(item, load)
    }

    pub fn addowner(
        base: &Base,
        cache: &Cache,
        item: &str,
        owner: &str,
        typ: &str,
        accept: &dyn Fn(&str, Option<&str>) -> bool,
        load: &dyn Fn(&str),
    ) -> Option<String> {
        if base.readonly {
            return None;
        }
        cache.cached(item, |i| load(i));
        // if (!defined cache->{item}) → create fresh entry when accept
        let needs_create = matches!(cache.probe(item), Probe::Absent | Probe::Deleted);
        if needs_create {
            if !accept(item, Some(typ)) {
                return None;
            }
            debug(
                &format!("db {}", base.name),
                &[format!("creating in-cache {}", item)],
            );
            cache
                .entries
                .borrow_mut()
                .insert(item.to_string(), Some(Entry::default()));
        }
        let mut entries = cache.entries.borrow_mut();
        if let Some(Some(entry)) = entries.get_mut(item) {
            if entry.owners.insert(owner.to_string()) {
                cache.dirty.borrow_mut().insert(item.to_string(), true);
            }
        }
        Some(owner.to_string())
    }

    pub fn removeowner(
        base: &Base,
        cache: &Cache,
        item: &str,
        owner: &str,
        load: &dyn Fn(&str),
    ) -> Option<String> {
        if base.readonly {
            return None;
        }
        cache.cached(item, |i| load(i))?;
        let mut entries = cache.entries.borrow_mut();
        if let Some(Some(entry)) = entries.get_mut(item) {
            if entry.owners.remove(owner) {
                cache.dirty.borrow_mut().insert(item.to_string(), true);
            }
            if entry.owners.is_empty() {
                if let Some(slot) = entries.get_mut(item) {
                    *slot = None;
                }
                cache.dirty.borrow_mut().insert(item.to_string(), true);
            }
        }
        Some(owner.to_string())
    }

    pub fn owners(cache: &Cache, item: &str, load: &dyn Fn(&str)) -> Vec<String> {
        match cache.cached(item, |i| load(i)) {
            Some(e) => e.owners.iter().cloned().collect(),
            None => Vec::new(),
        }
    }

    pub fn getfield(cache: &Cache, item: &str, field: &str, load: &dyn Fn(&str)) -> Option<String> {
        cache
            .cached(item, |i| load(i))?
            .fields
            .get(field)
            .cloned()
            .flatten()
    }

    pub fn setfield(
        base: &Base,
        cache: &Cache,
        item: &str,
        field: &str,
        value: &str,
        load: &dyn Fn(&str),
    ) -> Option<String> {
        if base.readonly {
            return None;
        }
        cache.cached(item, |i| load(i))?;
        let mut entries = cache.entries.borrow_mut();
        if let Some(Some(entry)) = entries.get_mut(item) {
            cache.dirty.borrow_mut().insert(item.to_string(), true);
            let stored = if super::PENDING_UNDEF.with(|f| f.get()) {
                None
            } else {
                Some(value.to_string())
            };
            entry.fields.insert(field.to_string(), stored);
            return Some(value.to_string());
        }
        None
    }

    pub fn removefield(
        base: &Base,
        cache: &Cache,
        item: &str,
        field: &str,
        load: &dyn Fn(&str),
    ) -> Option<()> {
        if base.readonly {
            return None;
        }
        cache.cached(item, |i| load(i))?;
        let mut entries = cache.entries.borrow_mut();
        if let Some(Some(entry)) = entries.get_mut(item) {
            cache.dirty.borrow_mut().insert(item.to_string(), true);
            entry.fields.remove(field);
        }
        Some(())
    }

    pub fn fields(cache: &Cache, item: &str, load: &dyn Fn(&str)) -> Vec<String> {
        match cache.cached(item, |i| load(i)) {
            Some(e) => e.fields.keys().cloned().collect(),
            None => Vec::new(),
        }
    }

    pub fn getflag(cache: &Cache, item: &str, flag: &str, load: &dyn Fn(&str)) -> Option<String> {
        match cache.cached(item, |i| load(i)) {
            Some(e) => Some(
                e.flags
                    .get(flag)
                    .cloned()
                    .unwrap_or_else(|| "false".to_string()),
            ),
            None => None,
        }
    }

    pub fn setflag(
        base: &Base,
        cache: &Cache,
        item: &str,
        flag: &str,
        value: &str,
        load: &dyn Fn(&str),
    ) -> Option<String> {
        if base.readonly {
            return None;
        }
        cache.cached(item, |i| load(i))?;
        let mut entries = cache.entries.borrow_mut();
        if let Some(Some(entry)) = entries.get_mut(item) {
            cache.dirty.borrow_mut().insert(item.to_string(), true);
            entry.flags.insert(flag.to_string(), value.to_string());
            return Some(value.to_string());
        }
        None
    }

    pub fn flags(cache: &Cache, item: &str, load: &dyn Fn(&str)) -> Vec<String> {
        match cache.cached(item, |i| load(i)) {
            Some(e) => e.flags.keys().cloned().collect(),
            None => Vec::new(),
        }
    }

    pub fn getvariable(
        cache: &Cache,
        item: &str,
        var: &str,
        load: &dyn Fn(&str),
    ) -> Option<String> {
        cache
            .cached(item, |i| load(i))?
            .variables
            .get(var)
            .cloned()
            .flatten()
    }

    pub fn setvariable(
        base: &Base,
        cache: &Cache,
        item: &str,
        var: &str,
        value: &str,
        load: &dyn Fn(&str),
    ) -> Option<String> {
        if base.readonly {
            return None;
        }
        cache.cached(item, |i| load(i))?;
        let mut entries = cache.entries.borrow_mut();
        if let Some(Some(entry)) = entries.get_mut(item) {
            cache.dirty.borrow_mut().insert(item.to_string(), true);
            entry
                .variables
                .insert(var.to_string(), Some(value.to_string()));
            return Some(value.to_string());
        }
        None
    }

    pub fn variables(cache: &Cache, item: &str, load: &dyn Fn(&str)) -> Vec<String> {
        match cache.cached(item, |i| load(i)) {
            Some(e) => e.variables.keys().cloned().collect(),
            None => Vec::new(),
        }
    }

    /// `Cache::shutdown` — remove() deleted markers, save() dirty items.
    pub fn shutdown(
        base: &Base,
        cache: &Cache,
        remove: &dyn Fn(&str) -> bool,
        save: &dyn Fn(&str, &Entry) -> bool,
    ) -> bool {
        if base.readonly {
            return true;
        }
        let mut ret = true;
        let items: Vec<(String, Option<Entry>, bool)> = cache
            .entries
            .borrow()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.clone(),
                    *cache.dirty.borrow().get(k).unwrap_or(&false),
                )
            })
            .collect();
        for (item, entry, dirty) in items {
            if entry.is_none() {
                if !remove(&item) {
                    ret = false;
                }
                cache.entries.borrow_mut().remove(&item);
            } else if dirty {
                if let Some(e) = &entry {
                    if !save(&item, e) {
                        ret = false;
                    }
                }
                cache.dirty.borrow_mut().insert(item, false);
            }
        }
        ret
    }

    /// `Copy::copy` — field/flag/variable/owner replication src→dest.
    pub fn copy(
        name: &str,
        item: &str,
        src: &Rc<dyn crate::db::Driver>,
        dest: &Rc<dyn crate::db::Driver>,
    ) {
        debug(
            &format!("db {}", name),
            &[format!(
                "copying {} from {} to {}",
                item,
                src.name(),
                dest.name()
            )],
        );
        let mut owners = src.owners(item);
        if owners.is_empty() {
            owners = vec!["unknown".to_string()];
        }
        for owner in owners {
            let template_name = src.getfield(item, "template");
            let typ = template_name
                .as_deref()
                .and_then(template::Template::get)
                .and_then(|t| t.field("type"))
                .unwrap_or_default();
            dest.addowner(item, &owner, &typ);
        }
        for field in src.fields(item) {
            // perl passes getfield's return verbatim — undef included
            match src.getfield(item, &field) {
                Some(v) => {
                    dest.setfield(item, &field, &v);
                }
                None => {
                    dest.setfield_opt(item, &field, None);
                }
            }
        }
        for flag in src.flags(item) {
            if let Some(v) = src.getflag(item, &flag) {
                dest.setflag(item, &flag, &v);
            }
        }
        for var in src.variables(item) {
            match src.getvariable(item, &var) {
                Some(v) => {
                    dest.setvariable(item, &var, &v);
                }
                None => {
                    dest.setvariable_opt(item, &var, None);
                }
            }
        }
    }
}
