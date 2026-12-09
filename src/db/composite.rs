//! `Debconf::DbDriver::{Stack,Copy,Backup,Pipe,Debug,LDAP}`.

use super::driver::{crud, debug, warn, Base};
use super::{format, Driver};
use std::cell::RefCell;
use std::rc::Rc;

/// `Debconf::DbDriver::Stack`
pub struct StackDriver {
    pub base: Base,
    pub stack: RefCell<Vec<Rc<dyn Driver>>>,
    pub stack_change_errors: RefCell<Vec<String>>,
}

type DriverFn<R> = dyn Fn(&Rc<dyn Driver>, &[&str]) -> Option<R>;

impl StackDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let stack_param = params
            .iter()
            .find(|(k, _)| k == "stack")
            .map(|(_, v)| v.clone());
        let mut stack = Vec::new();
        // perl `split(/\s*,\s/, $this->{stack})` — undef warns at
        // Stack.pm:22 ("in split", no var name); empty → no names.
        let names: Vec<String> = match &stack_param {
            Some(sp) => {
                let re = regex::Regex::new(r"\s*,\s").unwrap();
                // perl split (LIMIT=0) drops trailing empty fields
                let mut v: Vec<String> = re.split(sp).map(|x| x.to_string()).collect();
                while v.last().map(|x| x.is_empty()).unwrap_or(false) {
                    v.pop();
                }
                v
            }
            None => {
                eprintln!(
                    "Use of uninitialized value in split at /usr/share/perl5/Debconf/DbDriver/Stack.pm line 22."
                );
                Vec::new()
            }
        };
        for name in &names {
            let name = name.as_str();
            // perl split(/\s*,\s/) — trim each
            match super::driver_by_name(name) {
                Some(d) => stack.push(d),
                None => {
                    // error() exits when required (default true)
                    // but perl `next`s after error for non-required
                    let drv = StackDriver {
                        base: base.clone_shallow(),
                        stack: RefCell::new(Vec::new()),
                        stack_change_errors: RefCell::new(Vec::new()),
                    };
                    drv.base.error(&[format!(
                        "could not find a db named \"{}\" to use in the stack (it should be defined before the stack in the config file)",
                        name
                    )]);
                    // unreachable when required; for !required continue
                    continue;
                }
            }
        }
        let drv = StackDriver {
            base,
            stack: RefCell::new(stack),
            stack_change_errors: RefCell::new(Vec::new()),
        };
        if drv.stack.borrow().is_empty() {
            drv.base.error(&["stack is empty".to_string()]);
        }
        drv
    }

    /// `_query` — first driver returning defined/nonempty wins.
    fn query<R>(&self, cmd: &str, args: &[&str], f: &DriverFn<R>) -> Option<R> {
        debug(
            &format!("db {}", self.base.name),
            &[format!("trying to {}(..) ..", cmd)],
        );
        for driver in self.stack.borrow().iter() {
            if let Some(ret) = f(driver, args) {
                debug(
                    &format!("db {}", self.base.name),
                    &[format!("{} done by {}", cmd, driver.name())],
                );
                return Some(ret);
            }
        }
        None
    }

    /// `_change` — perl semantics exactly.
    fn change(
        &self,
        cmd: &str,
        args: &[&str],
        f: &DriverFn<String>,
        nochange_args: &[&str],
    ) -> Option<String> {
        let item = args.first().copied().unwrap_or("");
        debug(
            &format!("db {}", self.base.name),
            &[format!("trying to {}({} ..) ..", cmd, item)],
        );
        // pass 1: first existing non-readonly driver
        for driver in self.stack.borrow().iter() {
            if driver.exists(item) {
                if driver.readonly() {
                    break; // hit readonly — stop, fall to copy path
                }
                debug(
                    &format!("db {}", self.base.name),
                    &[format!("passing to {} ..", driver.name())],
                );
                return f(driver, args);
            }
        }
        // pass 2: find source + check no-change
        let mut src: Option<Rc<dyn Driver>> = None;
        for driver in self.stack.borrow().iter() {
            if driver.exists(item) {
                if let Some(ret) = self.nochange(driver, cmd, item, nochange_args) {
                    debug(
                        &format!("db {}", self.base.name),
                        &[format!(
                            "skipped {}({}) as it would have no effect",
                            cmd, item
                        )],
                    );
                    return Some(ret);
                }
                src = Some(driver.clone());
                break;
            }
        }
        // pass 3: find writer
        let mut writer: Option<Rc<dyn Driver>> = None;
        for driver in self.stack.borrow().iter() {
            if let Some(s) = &src {
                if Rc::ptr_eq(driver, s) {
                    self.stack_change_errors.borrow_mut().push(item.to_string());
                    return None;
                }
            }
            if !driver.readonly() {
                // perl: after `shift` x3, @_ = (owner, type) for
                // addowner → `accept($item, $_[1])` = the TYPE arg.
                let ok = if cmd == "addowner" {
                    driver.accept(item, args.get(2).copied())
                } else {
                    driver.accept(item, None)
                };
                if ok {
                    writer = Some(driver.clone());
                    break;
                }
            }
        }
        let writer = match writer {
            Some(w) => w,
            None => {
                debug(
                    &format!("db {}", self.base.name),
                    &[format!("FAILED {}", cmd)],
                );
                return None;
            }
        };
        if let Some(s) = &src {
            crud::copy(&self.base.name, item, s, &writer);
        }
        debug(
            &format!("db {}", self.base.name),
            &[format!("passing to {} ..", writer.name())],
        );
        f(&writer, args)
    }

    /// `_nochange` — returns Some(value) when the change is a no-op.
    fn nochange(
        &self,
        driver: &Rc<dyn Driver>,
        cmd: &str,
        item: &str,
        args: &[&str],
    ) -> Option<String> {
        let _ = self;
        match cmd {
            "addowner" => {
                let value = args.get(1).copied().unwrap_or("");
                for owner in driver.owners(item) {
                    if owner == value {
                        return Some(value.to_string());
                    }
                }
                None
            }
            "removeowner" => {
                let value = args.get(1).copied().unwrap_or("");
                for owner in driver.owners(item) {
                    if owner == value {
                        return None; // change needed
                    }
                }
                Some(value.to_string())
            }
            "removefield" => {
                let value = args.get(1).copied().unwrap_or("");
                for field in driver.fields(item) {
                    if field == value {
                        return None;
                    }
                }
                Some(value.to_string())
            }
            "setfield" | "setflag" | "setvariable" => {
                let (list, getv): (Vec<String>, &str) = match cmd {
                    "setfield" => (driver.fields(item), "field"),
                    "setflag" => (driver.flags(item), "flag"),
                    _ => (driver.variables(item), "var"),
                };
                let thing = args.get(1).copied().unwrap_or("");
                let value = args.get(2).copied().unwrap_or("");
                let current = match getv {
                    "field" => driver.getfield(item, thing),
                    "flag" => driver.getflag(item, thing),
                    _ => driver.getvariable(item, thing),
                };
                // perl: `return $currentvalue unless $exists` —
                // currentvalue is undef here → change proceeds.
                if !list.iter().any(|i| i == thing) {
                    return None;
                }
                if current.as_deref() == Some(value) {
                    return current;
                }
                None
            }
            _ => {
                warn(&[format!("internal error; bad command: {}", cmd)]);
                None
            }
        }
    }
}

impl Base {
    fn clone_shallow(&self) -> Base {
        Base {
            name: self.name.clone(),
            uid: self.uid,
            readonly: self.readonly,
            required: self.required,
            backup: self.backup,
            failed: std::cell::Cell::new(self.failed.get()),
            accept_type: None,
            reject_type: None,
            accept_name: None,
            reject_name: None,
            root: self.root.clone(),
        }
    }
}

impl Driver for StackDriver {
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
        super::driver::accept_with(&self.base, &|i, f| self.getfield(i, f), item, typ)
    }
    fn ispassword(&self, item: &str) -> bool {
        // Stack inherits Copy→DbDriver::ispassword → getfield template
        self.getfield(item, "template")
            .and_then(|t| super::template::Template::get(&t))
            .and_then(|t| t.field("type"))
            .as_deref()
            == Some("password")
    }
    fn iterator(&self) -> Vec<String> {
        // perl pops iterators off the END of @iterators — last stack
        // member first; %seen dedups first-seen.
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for d in self.stack.borrow().iter().rev() {
            for item in d.iterator() {
                if seen.insert(item.clone()) {
                    out.push(item);
                }
            }
        }
        out
    }
    fn stack_children(&self) -> Vec<Rc<dyn Driver>> {
        self.stack.borrow().clone()
    }
    fn exists(&self, item: &str) -> bool {
        self.stack.borrow().iter().any(|d| d.exists(item))
    }
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
        self.change(
            "addowner",
            &[item, owner, typ],
            &|d, a| d.addowner(a[0], a[1], a[2]),
            &[item, owner, typ],
        )
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        self.change(
            "removeowner",
            &[item, owner],
            &|d, a| d.removeowner(a[0], a[1]),
            &[item, owner],
        )
    }
    fn owners(&self, item: &str) -> Vec<String> {
        self.query("owners", &[item], &|d, a| {
            let v = d.owners(a[0]);
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        })
        .unwrap_or_default()
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        self.query("getfield", &[item, field], &|d, a| d.getfield(a[0], a[1]))
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        self.change(
            "setfield",
            &[item, field, value],
            &|d, a| d.setfield(a[0], a[1], a[2]),
            &[item, field, value],
        )
    }
    fn setfield_opt(&self, item: &str, field: &str, value: Option<&str>) -> Option<String> {
        if value.is_none() {
            // Stack.pm:112 — _change debug string interpolates @_;
            // undef value is $_[1].
            eprintln!(
                "Use of uninitialized value $_[1] in join or string at /usr/share/perl5/Debconf/DbDriver/Stack.pm line 112{}.",
                crate::frontend::input_loc_pub()
            );
            super::driver::PENDING_UNDEF.with(|f| f.set(true));
            let r = self.setfield(item, field, "");
            super::driver::PENDING_UNDEF.with(|f| f.set(false));
            return r;
        }
        self.setfield(item, field, value.unwrap())
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        let r = self.change(
            "removefield",
            &[item, field],
            &|d, a| d.removefield(a[0], a[1]).map(|_| String::new()),
            &[item, field],
        );
        r.map(|_| ())
    }
    fn fields(&self, item: &str) -> Vec<String> {
        self.query("fields", &[item], &|d, a| {
            let v = d.fields(a[0]);
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        })
        .unwrap_or_default()
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        self.query("getflag", &[item, flag], &|d, a| d.getflag(a[0], a[1]))
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        self.change(
            "setflag",
            &[item, flag, value],
            &|d, a| d.setflag(a[0], a[1], a[2]),
            &[item, flag, value],
        )
    }
    fn flags(&self, item: &str) -> Vec<String> {
        self.query("flags", &[item], &|d, a| {
            let v = d.flags(a[0]);
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        })
        .unwrap_or_default()
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        self.query("getvariable", &[item, var], &|d, a| {
            d.getvariable(a[0], a[1])
        })
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        self.change(
            "setvariable",
            &[item, var, value],
            &|d, a| d.setvariable(a[0], a[1], a[2]),
            &[item, var, value],
        )
    }
    fn variables(&self, item: &str) -> Vec<String> {
        self.query("variables", &[item], &|d, a| {
            let v = d.variables(a[0]);
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        })
        .unwrap_or_default()
    }
    fn remove(&self, _item: &str) -> Option<()> {
        None
    }
    fn copy(&self, item: &str, src: &Rc<dyn Driver>, dest: &Rc<dyn Driver>) {
        crud::copy(&self.base.name, item, src, dest);
    }
    fn shutdown(&self) {
        let mut ret = true;
        for d in self.stack.borrow().iter() {
            // perl: ret=undef if not defined shutdown — our shutdown
            // returns () so treat as defined unless driver marks failed
            d.shutdown();
            if d.failed() {
                ret = false;
            }
        }
        if !self.stack_change_errors.borrow().is_empty() {
            self.base.error(&[format!(
                "unable to save changes to: {}",
                self.stack_change_errors.borrow().join(" ")
            )]);
            ret = false;
        }
        let _ = ret;
    }
}

/// `Debconf::DbDriver::Copy` — bare pass-through copy target.
pub struct CopyDriver {
    pub base: Base,
}

impl CopyDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        CopyDriver {
            base: Base::new(params),
        }
    }
}

impl Driver for CopyDriver {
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
        driver_accept(&self.base, item, typ)
    }
    fn iterator(&self) -> Vec<String> {
        Vec::new()
    }
    fn exists(&self, _item: &str) -> bool {
        false
    }
    fn addowner(&self, _i: &str, _o: &str, _t: &str) -> Option<String> {
        None
    }
    fn removeowner(&self, _i: &str, _o: &str) -> Option<String> {
        None
    }
    fn owners(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn getfield(&self, _i: &str, _f: &str) -> Option<String> {
        None
    }
    fn setfield(&self, _i: &str, _f: &str, _v: &str) -> Option<String> {
        None
    }
    fn removefield(&self, _i: &str, _f: &str) -> Option<()> {
        None
    }
    fn fields(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn getflag(&self, _i: &str, _f: &str) -> Option<String> {
        None
    }
    fn setflag(&self, _i: &str, _f: &str, _v: &str) -> Option<String> {
        None
    }
    fn flags(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn getvariable(&self, _i: &str, _v: &str) -> Option<String> {
        None
    }
    fn setvariable(&self, _i: &str, _v: &str, _val: &str) -> Option<String> {
        None
    }
    fn variables(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn remove(&self, _i: &str) -> Option<()> {
        None
    }
    fn copy(&self, item: &str, src: &Rc<dyn Driver>, dest: &Rc<dyn Driver>) {
        crud::copy(&self.base.name, item, src, dest);
    }
    fn shutdown(&self) {}
}

fn driver_accept(base: &Base, item: &str, typ: Option<&str>) -> bool {
    // Copy has no cache — getfield lookups return None; template type
    // lookup falls through accept_with's `None => return true` branch.
    super::driver::accept_with(base, &|_, _| None, item, typ)
}

/// `Debconf::DbDriver::Backup` — mirrors writes to backupdb.
pub struct BackupDriver {
    pub base: Base,
    pub db: RefCell<Option<Rc<dyn Driver>>>,
    pub backupdb: RefCell<Option<Rc<dyn Driver>>>,
}

impl BackupDriver {
    /// perl Backup->new(db => $obj, backupdb => $obj) — params may be
    /// driver OBJECTS (ref), not names.
    pub fn with_dbs(name: &str, db: Rc<dyn Driver>, backupdb: Rc<dyn Driver>) -> Self {
        let mut base = Base::new(&[]);
        base.name = name.to_string();
        base.required = false;
        BackupDriver {
            base,
            db: RefCell::new(Some(db)),
            backupdb: RefCell::new(Some(backupdb)),
        }
    }

    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let drv = BackupDriver {
            base,
            db: RefCell::new(None),
            backupdb: RefCell::new(None),
        };
        for f in ["db", "backupdb"] {
            let name = get(f).unwrap_or_default();
            match super::driver_by_name(&name) {
                Some(d) => {
                    if f == "db" {
                        *drv.db.borrow_mut() = Some(d);
                    } else {
                        *drv.backupdb.borrow_mut() = Some(d);
                    }
                }
                None => {
                    drv.base
                        .error(&[format!("could not find a db named \"{}\"", name)]);
                }
            }
        }
        drv
    }

    fn db(&self) -> Rc<dyn Driver> {
        self.db.borrow().clone().expect("backup db")
    }
    fn backupdb(&self) -> Rc<dyn Driver> {
        self.backupdb.borrow().clone().expect("backupdb")
    }
}

impl Driver for BackupDriver {
    fn name(&self) -> &str {
        &self.base.name
    }
    fn uid(&self) -> u64 {
        self.base.uid
    }
    fn readonly(&self) -> bool {
        self.db().readonly()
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
        self.db().accept(item, typ)
    }
    fn ispassword(&self, item: &str) -> bool {
        self.db().ispassword(item)
    }
    fn iterator(&self) -> Vec<String> {
        self.db().iterator()
    }
    fn exists(&self, item: &str) -> bool {
        self.db().exists(item)
    }
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
        let r = self.db().addowner(item, owner, typ);
        if r.is_some() {
            let _ = self.backupdb().addowner(item, owner, typ);
        }
        r
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        let r = self.db().removeowner(item, owner);
        if r.is_some() {
            let _ = self.backupdb().removeowner(item, owner);
        }
        r
    }
    fn owners(&self, item: &str) -> Vec<String> {
        self.db().owners(item)
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        self.db().getfield(item, field)
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        let r = self.db().setfield(item, field, value);
        if r.is_some() {
            let _ = self.backupdb().setfield(item, field, value);
        }
        r
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        let r = self.db().removefield(item, field);
        if r.is_some() {
            let _ = self.backupdb().removefield(item, field);
        }
        r
    }
    fn fields(&self, item: &str) -> Vec<String> {
        self.db().fields(item)
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        self.db().getflag(item, flag)
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        let r = self.db().setflag(item, flag, value);
        if r.is_some() {
            let _ = self.backupdb().setflag(item, flag, value);
        }
        r
    }
    fn flags(&self, item: &str) -> Vec<String> {
        self.db().flags(item)
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        self.db().getvariable(item, var)
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        let r = self.db().setvariable(item, var, value);
        if r.is_some() {
            let _ = self.backupdb().setvariable(item, var, value);
        }
        r
    }
    fn variables(&self, item: &str) -> Vec<String> {
        self.db().variables(item)
    }
    fn remove(&self, _item: &str) -> Option<()> {
        None
    }
    fn copy(&self, item: &str, _src: &Rc<dyn Driver>, _dest: &Rc<dyn Driver>) {
        // Backup::copy → SUPER::copy($item, $this->{db}, $this->{backupdb})
        crud::copy(&self.base.name.clone(), item, &self.db(), &self.backupdb());
    }
    fn shutdown(&self) {
        self.backupdb().shutdown();
        self.db().shutdown();
    }
}

/// `Debconf::DbDriver::Pipe` — stdin/stdout 822 stream db.
pub struct PipeDriver {
    pub base: Base,
    pub cache: super::driver::Cache,
    /// fd numbers: infd/outfd; 'none' or absent → stdin/stdout
    pub infd: Option<String>,
    pub outfd: Option<String>,
}

impl PipeDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let format_name = get("format").unwrap_or_else(|| "822".to_string());
        if format_name.is_empty() {
            base.error(&["No format specified".to_string()]);
        }
        crate::frontend::eval_tick();
        if format_name != "822" {
            base.error(&[format!(
                "Error setting up format object {}: Can't locate Debconf/Format/{}.pm in @INC",
                format_name, format_name
            )]);
        }
        let infd = get("infd");
        let outfd = get("outfd");
        let drv = PipeDriver {
            base,
            cache: super::driver::Cache::new(),
            infd,
            outfd,
        };
        debug(
            &format!("db {}", drv.base.name),
            &["loading database".to_string()],
        );
        // read all records from infd (default stdin)
        let input: Vec<u8> = if let Some(fd) = &drv.infd {
            if fd == "none" {
                Vec::new()
            } else {
                match fd.parse::<i32>() {
                    Ok(n) => read_fd(n),
                    Err(_) => {
                        drv.base
                            .error(&[format!("could not open file descriptor #{}: {}", fd, "")]);
                        Vec::new()
                    }
                }
            }
        } else {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut buf);
            buf
        };
        let mut reader = std::io::Cursor::new(input);
        let mut ln = 0u64;
        loop {
            use std::io::BufRead;
            if reader.fill_buf().map(|b| b.is_empty()).unwrap_or(true) {
                break;
            }
            let mut ctx = format::ReadCtx {
                fh_name: "STDIN",
                line_no: &mut ln,
            };
            match format::read_record(&mut reader, &mut ctx) {
                format::ReadResult::Record(n, e) => {
                    drv.cache.insert_raw(n, Some(e));
                }
                format::ReadResult::None => {
                    // Pipe.pm:48 `$this->{cache}->{$item}=$cache`
                    eprintln!(
                        "Use of uninitialized value $item in hash element at /usr/share/perl5/Debconf/DbDriver/Pipe.pm line 48, <STDIN> line {}.",
                        ln
                    );
                    drv.cache.insert_raw(String::new(), None);
                }
            }
        }
        drv
    }
}

fn read_fd(fd: i32) -> Vec<u8> {
    use std::io::Read;
    // open via /proc/self/fd — equivalent to perl's `<&=` dup for reads
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(format!("/proc/self/fd/{}", fd)) {
        let _ = f.read_to_end(&mut buf);
    }
    buf
}

impl Driver for PipeDriver {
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
        super::driver::accept_with(&self.base, &|i, f| self.getfield(i, f), item, typ)
    }
    fn ispassword(&self, item: &str) -> bool {
        super::driver::ispassword_with(&|i, f| self.getfield(i, f), item)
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
            &|i, t| self.accept(i, t),
            &|_| {},
        )
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        crud::removeowner(&self.base, &self.cache, item, owner, &|_| {})
    }
    fn owners(&self, item: &str) -> Vec<String> {
        crud::owners(&self.cache, item, &|_| {})
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        crud::getfield(&self.cache, item, field, &|_| {})
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        crud::setfield(&self.base, &self.cache, item, field, value, &|_| {})
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        crud::removefield(&self.base, &self.cache, item, field, &|_| {})
    }
    fn fields(&self, item: &str) -> Vec<String> {
        crud::fields(&self.cache, item, &|_| {})
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        crud::getflag(&self.cache, item, flag, &|_| {})
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        crud::setflag(&self.base, &self.cache, item, flag, value, &|_| {})
    }
    fn flags(&self, item: &str) -> Vec<String> {
        crud::flags(&self.cache, item, &|_| {})
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        crud::getvariable(&self.cache, item, var, &|_| {})
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        crud::setvariable(&self.base, &self.cache, item, var, value, &|_| {})
    }
    fn variables(&self, item: &str) -> Vec<String> {
        crud::variables(&self.cache, item, &|_| {})
    }
    fn remove(&self, _item: &str) -> Option<()> {
        None
    }
    fn shutdown(&self) {
        if self.readonly() {
            return;
        }
        // write all defined cache items sorted to outfd (default stdout)
        let mut out: Vec<u8> = Vec::new();
        let mut items = self.cache.defined_items();
        items.sort();
        for item in items {
            let entries = self.cache.entries.borrow();
            if let Some(Some(e)) = entries.get(&item) {
                let mut ln = 0u64;
                let _ = format::write_record(&mut out, e, &item, "STDOUT", &mut ln);
            }
        }
        // outfd
        let target: Option<i32> = match &self.outfd {
            Some(fd) if fd != "none" => fd.parse().ok(),
            Some(_) => None, // 'none'
            None => Some(1),
        };
        if let Some(fd) = target {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .write(true)
                .open(format!("/proc/self/fd/{}", fd))
            {
                let _ = f.write_all(&out);
                let _ = f.sync_all();
            }
        }
    }
}

/// `Debconf::DbDriver::Debug` — wraps another driver, logs calls.
pub struct DebugDriver {
    pub base: Base,
    pub db: RefCell<Option<Rc<dyn Driver>>>,
}

impl DebugDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let dbname = params
            .iter()
            .find(|(k, _)| k == "db")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let drv = DebugDriver {
            base,
            db: RefCell::new(None),
        };
        match super::driver_by_name(&dbname) {
            Some(d) => *drv.db.borrow_mut() = Some(d),
            None => drv.base.error(&["could not find db".to_string()]),
        }
        drv
    }
    fn inner(&self) -> Rc<dyn Driver> {
        self.db.borrow().clone().expect("debug db")
    }
}

macro_rules! _unused_debug_fwd {
    ($name:ident, $ret:ty, $args:expr, $call:expr) => {
        fn $name(&self, item: &str) -> $ret {
            let d = self.inner();
            let args: Vec<String> = $args;
            debug(
                &format!("db {}", self.base.name),
                &[format!(
                    "running {}({}) ..",
                    stringify!($name),
                    args.join(",")
                )],
            );
            let r = $call(&d);
            debug(
                &format!("db {}", self.base.name),
                &[format!("{} returned {:?}", stringify!($name), r.is_some())],
            );
            r
        }
    };
}

impl Driver for DebugDriver {
    fn name(&self) -> &str {
        &self.base.name
    }
    fn uid(&self) -> u64 {
        self.base.uid
    }
    fn readonly(&self) -> bool {
        self.inner().readonly()
    }
    fn required(&self) -> bool {
        self.base.required
    }
    fn backup(&self) -> bool {
        self.inner().backup()
    }
    fn failed(&self) -> bool {
        self.base.failed.get()
    }
    fn mark_failed(&self) {
        self.base.failed.set(true);
    }
    fn accept(&self, item: &str, typ: Option<&str>) -> bool {
        self.inner().accept(item, typ)
    }
    fn ispassword(&self, item: &str) -> bool {
        self.inner().ispassword(item)
    }
    fn iterator(&self) -> Vec<String> {
        self.inner().iterator()
    }
    fn exists(&self, item: &str) -> bool {
        self.inner().exists(item)
    }
    fn addowner(&self, item: &str, owner: &str, typ: &str) -> Option<String> {
        let d = self.inner();
        debug(
            &format!("db {}", self.base.name),
            &[format!(
                "running addowner('{}','{}','{}') ..",
                item, owner, typ
            )],
        );
        let r = d.addowner(item, owner, typ);
        debug(
            &format!("db {}", self.base.name),
            &[format!("addowner returned {:?}", r)],
        );
        r
    }
    fn removeowner(&self, item: &str, owner: &str) -> Option<String> {
        self.inner().removeowner(item, owner)
    }
    fn owners(&self, item: &str) -> Vec<String> {
        self.inner().owners(item)
    }
    fn getfield(&self, item: &str, field: &str) -> Option<String> {
        self.inner().getfield(item, field)
    }
    fn setfield(&self, item: &str, field: &str, value: &str) -> Option<String> {
        self.inner().setfield(item, field, value)
    }
    fn removefield(&self, item: &str, field: &str) -> Option<()> {
        self.inner().removefield(item, field)
    }
    fn fields(&self, item: &str) -> Vec<String> {
        self.inner().fields(item)
    }
    fn getflag(&self, item: &str, flag: &str) -> Option<String> {
        self.inner().getflag(item, flag)
    }
    fn setflag(&self, item: &str, flag: &str, value: &str) -> Option<String> {
        self.inner().setflag(item, flag, value)
    }
    fn flags(&self, item: &str) -> Vec<String> {
        self.inner().flags(item)
    }
    fn getvariable(&self, item: &str, var: &str) -> Option<String> {
        self.inner().getvariable(item, var)
    }
    fn setvariable(&self, item: &str, var: &str, value: &str) -> Option<String> {
        self.inner().setvariable(item, var, value)
    }
    fn variables(&self, item: &str) -> Vec<String> {
        self.inner().variables(item)
    }
    fn remove(&self, item: &str) -> Option<()> {
        self.inner().remove(item)
    }
    fn copy(&self, item: &str, src: &Rc<dyn Driver>, dest: &Rc<dyn Driver>) {
        self.inner().copy(item, src, dest);
    }
    fn shutdown(&self) {
        self.inner().shutdown();
    }
}

/// `Debconf::DbDriver::LDAP` — Net::LDAP backend; we error like perl
/// does when Net::LDAP is unavailable, and otherwise report unsupported.
pub struct LdapDriver {
    pub base: Base,
}

impl LdapDriver {
    pub fn new(params: &[(String, String)]) -> Self {
        let base = Base::new(params);
        let drv = LdapDriver { base };
        drv.base.error(&[format!(
            "LDAP db driver not supported: {}",
            params
                .iter()
                .find(|(k, _)| k == "hostname")
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        )]);
        drv
    }
}

impl Driver for LdapDriver {
    fn name(&self) -> &str {
        &self.base.name
    }
    fn uid(&self) -> u64 {
        self.base.uid
    }
    fn readonly(&self) -> bool {
        true
    }
    fn required(&self) -> bool {
        self.base.required
    }
    fn backup(&self) -> bool {
        false
    }
    fn failed(&self) -> bool {
        true
    }
    fn mark_failed(&self) {}
    fn accept(&self, _i: &str, _t: Option<&str>) -> bool {
        false
    }
    fn iterator(&self) -> Vec<String> {
        Vec::new()
    }
    fn exists(&self, _i: &str) -> bool {
        false
    }
    fn addowner(&self, _i: &str, _o: &str, _t: &str) -> Option<String> {
        None
    }
    fn removeowner(&self, _i: &str, _o: &str) -> Option<String> {
        None
    }
    fn owners(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn getfield(&self, _i: &str, _f: &str) -> Option<String> {
        None
    }
    fn setfield(&self, _i: &str, _f: &str, _v: &str) -> Option<String> {
        None
    }
    fn removefield(&self, _i: &str, _f: &str) -> Option<()> {
        None
    }
    fn fields(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn getflag(&self, _i: &str, _f: &str) -> Option<String> {
        None
    }
    fn setflag(&self, _i: &str, _f: &str, _v: &str) -> Option<String> {
        None
    }
    fn flags(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn getvariable(&self, _i: &str, _v: &str) -> Option<String> {
        None
    }
    fn setvariable(&self, _i: &str, _v: &str, _val: &str) -> Option<String> {
        None
    }
    fn variables(&self, _i: &str) -> Vec<String> {
        Vec::new()
    }
    fn remove(&self, _i: &str) -> Option<()> {
        None
    }
    fn shutdown(&self) {}
}
