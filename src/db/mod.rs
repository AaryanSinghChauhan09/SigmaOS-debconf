//! Debconf::Db subsystem — driver registry, config database stack,
//! question/template objects.
//!
//! Byte-compatible port of the perl `Debconf::*` modules used by
//! debconf-set-selections, debconf-copydb, debconf-show and friends:
//! `Debconf::Config`, `Debconf::Db`, `Debconf::DbDriver` (+ File,
//! Directory, DirTree, PackageDir, Pipe, Stack, Copy, Backup, Debug,
//! LDAP), `Debconf::Format::822`, `Debconf::Question`,
//! `Debconf::Template`, `Debconf::Priority`, `Debconf::Log`.

#![allow(clippy::too_many_arguments)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

pub mod composite;
pub mod config;
pub mod directory;
pub mod driver;
pub mod file;
pub mod format;
pub mod priority;
pub mod question;
pub mod template;

/// One config.dat record: owners + fields + variables + flags.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub owners: BTreeSet<String>,
    /// undef-able values (perl hash elements can be undef).
    pub fields: BTreeMap<String, Option<String>>,
    pub variables: BTreeMap<String, Option<String>>,
    pub flags: BTreeMap<String, String>,
}

/// Driver object — every perl `Debconf::DbDriver::*` instance.
pub trait Driver {
    fn name(&self) -> &str;
    fn uid(&self) -> u64;
    fn readonly(&self) -> bool;
    fn required(&self) -> bool;
    fn backup(&self) -> bool;
    fn failed(&self) -> bool;
    fn mark_failed(&self);
    /// perl `accept($item, $type)` — accept_type/reject_type regexes and
    /// name filters from the config stanza.
    fn accept(&self, item: &str, typ: Option<&str>) -> bool;
    /// `ispassword` — template lookup; implemented on the base.
    fn ispassword(&self, item: &str) -> bool {
        let _ = item;
        false
    }

    fn iterator(&self) -> Vec<String>;
    /// Stack drivers expose their member drivers (perl `$driver->{stack}`).
    fn stack_children(&self) -> Vec<Rc<dyn Driver>> {
        Vec::new()
    }
    /// Cache/Filesystem `exists` probe (three-state internally).
    fn exists(&self, item: &str) -> bool;
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String>;
    fn removeowner(&self, item: &str, owner: &str) -> Option<String>;
    fn owners(&self, item: &str) -> Vec<String>;
    fn getfield(&self, item: &str, field: &str) -> Option<String>;
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String>;
    /// perl setfield with a possibly-undef value.
    fn setfield_opt(&self, item: &str, field: &str, value: Option<&str>) -> Option<String> {
        self.setfield(item, field, value.unwrap_or_default())
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()>;
    fn fields(&self, item: &str) -> Vec<String>;
    fn getflag(&self, item: &str, flag: &str) -> Option<String>;
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String>;
    fn flags(&self, item: &str) -> Vec<String>;
    fn getvariable(&self, item: &str, var: &str) -> Option<String>;
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String>;
    fn setvariable_opt(&self, item: &str, var: &str, value: Option<&str>) -> Option<String> {
        self.setvariable(item, var, value.unwrap_or_default())
    }
    fn variables(&self, item: &str) -> Vec<String>;
    fn remove(&self, item: &str) -> Option<()>;
    /// `Debconf::DbDriver::Copy::copy` semantics — only meaningful on
    /// Copy-derived drivers; others inherit the same field copy.
    fn copy(&self, item: &str, src: &Rc<dyn Driver>, dest: &Rc<dyn Driver>) {
        driver::crud::copy(self.name(), item, src, dest);
    }
    fn shutdown(&self);
}

thread_local! {
    /// `%Debconf::DbDriver::drivers`
    static DRIVERS: RefCell<HashMap<String, Rc<dyn Driver>>> = RefCell::new(HashMap::new());
    /// `Debconf::Db` package globals.
    static DB: RefCell<DbGlobals> = RefCell::new(DbGlobals::default());
    static NEXT_UID: RefCell<u64> = const { RefCell::new(1) };
}

#[derive(Default)]
pub struct DbGlobals {
    pub config: Option<Rc<dyn Driver>>,
    pub templates: Option<Rc<dyn Driver>>,
}

pub fn next_uid() -> u64 {
    NEXT_UID.with(|n| {
        let mut n = n.borrow_mut();
        let v = *n;
        *n += 1;
        v
    })
}

pub fn register_driver(name: &str, drv: Rc<dyn Driver>) {
    DRIVERS.with(|d| {
        d.borrow_mut().insert(name.to_string(), drv);
    });
}

pub fn driver_by_name(name: &str) -> Option<Rc<dyn Driver>> {
    DRIVERS.with(|d| d.borrow().get(name).cloned())
}

pub fn drivers_map() -> Vec<(String, Rc<dyn Driver>)> {
    DRIVERS.with(|d| {
        let mut v: Vec<_> = d
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    })
}

/// `Debconf::Db->driver($name)`.
pub fn driver(name: &str) -> Option<Rc<dyn Driver>> {
    driver_by_name(name)
}

thread_local! {
    /// perl `UNIVERSAL::can` guard — the `eval "use Debconf::DbDriver::X"`
    /// runs only the first time each driver type is made.
    static DRIVER_EVALED: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// `Debconf::Db->makedriver(%config)` — perl dies on missing driver type
/// or a driver `new` failure; returns the driver object.
pub fn makedriver(params: &[(String, String)]) -> Result<Rc<dyn Driver>, String> {
    let get =
        |k: &str| -> Option<String> { params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()) };
    let driver_type = match get("driver") {
        Some(t) if !t.is_empty() => t,
        _ => {
            return Err(
                "driver type not specified (perhaps you need to re-read debconf.conf(5)) at /usr/share/perl5/Debconf/Db.pm line 36.\n"
                    .to_string(),
            )
        }
    };
    if DRIVER_EVALED.with(|d| d.borrow_mut().insert(driver_type.clone())) {
        crate::frontend::eval_tick();
    }
    let drv = driver::make_driver(&driver_type, params)?;
    let name = drv.name().to_string();
    register_driver(&name, drv.clone());
    Ok(drv)
}

/// `Debconf::Db->load` — after Config::load, resolve the named
/// Config:/Templates: drivers.
pub fn db_load() -> Result<(), String> {
    db_load_defaults(&[])
}

/// `Debconf::Db->load(@defaults)` — extra params merged into every
/// stanza before the stanza's own fields (e.g. readonly=>'true').
pub fn db_load_defaults(defaults: &[(&str, &str)]) -> Result<(), String> {
    config::load_config_file_defaults(None, defaults)?;
    let cfg_name = config::config_value("config");
    let tpl_name = config::config_value("templates");
    let config = driver(&cfg_name).ok_or_else(|| {
        format!(
            "Configuration database \"{}\" was not initialized.\n",
            cfg_name
        )
    })?;
    let templates = driver(&tpl_name)
        .ok_or_else(|| format!("Template database \"{}\" was not initialized.\n", tpl_name))?;
    DB.with(|d| {
        let mut d = d.borrow_mut();
        d.config = Some(config);
        d.templates = Some(templates);
    });
    Ok(())
}

/// `$Debconf::Db::config = $driver` (debconf-show --db).
pub fn set_config_db(d: Rc<dyn Driver>) {
    DB.with(|db| db.borrow_mut().config = Some(d));
}

/// `$Debconf::Db::config`.
pub fn config_db() -> Option<Rc<dyn Driver>> {
    DB.with(|d| d.borrow().config.clone())
}

/// `$Debconf::Db::templates`.
pub fn templates_db() -> Option<Rc<dyn Driver>> {
    DB.with(|d| d.borrow().templates.clone())
}

/// `Debconf::Db->save`.
pub fn db_save() {
    if let Some(c) = config_db() {
        c.shutdown();
    }
    if let Some(t) = templates_db() {
        t.shutdown();
    }
    DB.with(|d| {
        let mut d = d.borrow_mut();
        d.config = None;
        d.templates = None;
    });
}

/// Reset all global state — for tests.
pub fn reset() {
    DRIVERS.with(|d| d.borrow_mut().clear());
    DB.with(|d| *d.borrow_mut() = DbGlobals::default());
}
