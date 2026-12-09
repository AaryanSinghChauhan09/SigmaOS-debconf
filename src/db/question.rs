//! `Debconf::Question` — question objects backed by the config db.

use super::{template, Driver};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    /// `%question` package global.
    static QUESTIONS: RefCell<HashMap<String, Rc<Question>>> = RefCell::new(HashMap::new());
}

/// perl `fields` object — name + priority.
pub struct Question {
    pub name: String,
    /// `priority` object field (set by ConfModule input command).
    pub priority: RefCell<Option<String>>,
}

fn cdb() -> Option<Rc<dyn Driver>> {
    super::config_db()
}

/// perl `Can't call method "$m" on an undefined value at FILE line N.`
fn cant_call_template(method: &str, line: u32) -> ! {
    eprintln!(
        "Can't call method \"{}\" on an undefined value at /usr/share/perl5/Debconf/Question.pm line {}.",
        method, line
    );
    std::process::exit(255);
}

/// perl `\s` in this context: [\t\n\r\f\v ] — space class for
/// `,\s+` splitting.
fn is_perl_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// `split /(\\[, ]|,\s+)/` chunk-walk shared by choices_split and
/// value_split: `\,`/`\ ` escape chunks contribute the literal char,
/// `,\s+` chunks end the item.
fn split_items(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 1 < bytes.len()
            && (bytes[i + 1] == b',' || bytes[i + 1] == b' ')
        {
            // `\\[, ]` chunk → contributes the escaped char.
            cur.push(bytes[i + 1]);
            i += 2;
        } else if bytes[i] == b',' {
            let mut j = i + 1;
            while j < bytes.len() && is_perl_space(bytes[j]) {
                j += 1;
            }
            if j > i + 1 {
                // `,\s+` chunk → item boundary.
                out.push(String::from_utf8_lossy(&cur).into_owned());
                cur.clear();
                i = j;
            } else {
                cur.push(b',');
                i += 1;
            }
        } else {
            cur.push(bytes[i]);
            i += 1;
        }
    }
    if !cur.is_empty() {
        out.push(String::from_utf8_lossy(&cur).into_owned());
    }
    out
}

impl Question {
    /// `Question::get` — cached or fresh when config db has the item.
    pub fn get(name: &str) -> Option<Rc<Question>> {
        if let Some(q) = QUESTIONS.with(|q| q.borrow().get(name).cloned()) {
            return Some(q);
        }
        if cdb().map(|d| d.exists(name)).unwrap_or(false) {
            let q = Rc::new(Question {
                name: name.to_string(),
                priority: RefCell::new(None),
            });
            QUESTIONS.with(|m| {
                m.borrow_mut().insert(name.to_string(), q.clone());
            });
            return Some(q);
        }
        None
    }

    /// `Question::new` — perl dies if the name is already cached;
    /// returns undef when `addowner` fails.
    pub fn new(name: String, owner: &str, typ: &str) -> Option<Rc<Question>> {
        if QUESTIONS.with(|q| q.borrow().contains_key(&name)) {
            eprintln!(
                "A question called \"{}\" already exists at /usr/share/perl5/Debconf/Question.pm line 24.",
                name
            );
            std::process::exit(255);
        }
        let q = Rc::new(Question {
            name: name.clone(),
            priority: RefCell::new(None),
        });
        cdb().and_then(|d| d.addowner(&name, owner, typ))?;
        q.set_flag_raw("seen", "false");
        QUESTIONS.with(|m| {
            m.borrow_mut().insert(name, q.clone());
        });
        Some(q)
    }

    /// `Question::iterator` — all config db items.
    pub fn iterator() -> Vec<Rc<Question>> {
        match cdb() {
            Some(d) => d
                .iterator()
                .into_iter()
                .filter_map(|n| Question::get(&n))
                .collect(),
            None => Vec::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn template_name(&self) -> Option<String> {
        cdb()?.getfield(&self.name, "template")
    }

    /// `$this->template` — Template object or undef.
    pub fn template(&self) -> Option<Rc<template::Template>> {
        self.template_name()
            .and_then(|n| template::Template::get(&n))
    }

    /// `template($name)` setter — returns the Template object (or
    /// undef) like perl.
    pub fn template_set(&self, name: Option<&str>) -> Option<Rc<template::Template>> {
        let db = cdb()?;
        let old = db.getfield(&self.name, "template");
        let new = name.map(|s| s.to_string());
        if old != new {
            if let Some(o) = &old {
                if !o.is_empty() {
                    if let Some(t) = super::templates_db() {
                        t.removeowner(o, &self.name);
                    }
                }
            }
            match &new {
                Some(n) => {
                    db.setfield(&self.name, "template", n);
                    if let Some(t) = super::templates_db() {
                        let typ = t.getfield(n, "type").unwrap_or_default();
                        t.addowner(n, &self.name, &typ);
                    }
                }
                None => {
                    db.setfield_opt(&self.name, "template", None);
                }
            }
        }
        self.template()
    }

    /// `addowner` — returns driver result (Some = defined).
    pub fn addowner_ret(&self, owner: &str, typ: &str) -> Option<String> {
        cdb().and_then(|d| d.addowner(&self.name, owner, typ))
    }

    pub fn addowner(&self, owner: &str, typ: &str) {
        let _ = self.addowner_ret(owner, typ);
    }

    /// `removeowner` — perl: bail unless removeowner succeeds; then
    /// drop template owner + cache entry when the item is gone.
    pub fn removeowner(&self, owner: &str) {
        let template = cdb().and_then(|d| d.getfield(&self.name, "template"));
        let removed = cdb()
            .and_then(|d| d.removeowner(&self.name, owner))
            .is_some();
        if !removed {
            return;
        }
        let item_gone = cdb().map(|d| !d.exists(&self.name)).unwrap_or(false);
        if let (Some(tpl), true) = (&template, item_gone) {
            if !tpl.is_empty() {
                if let Some(t) = super::templates_db() {
                    t.removeowner(tpl, &self.name);
                }
            }
            QUESTIONS.with(|m| {
                m.borrow_mut().remove(&self.name);
            });
        }
    }

    /// `owners` — join(", ", sort(...)) — already a string in perl.
    pub fn owners(&self) -> Vec<String> {
        let mut o = cdb().map(|d| d.owners(&self.name)).unwrap_or_default();
        o.sort();
        o
    }

    pub fn owners_str(&self) -> String {
        self.owners().join(", ")
    }

    /// `priority` object field.
    pub fn priority_obj(&self) -> Option<String> {
        self.priority.borrow().clone()
    }
    pub fn set_priority_obj(&self, v: Option<&str>) {
        *self.priority.borrow_mut() = v.map(|s| s.to_string());
    }

    /// `priority()` — config 'priority' field mapped through
    /// Debconf::Priority (used by Passthrough INPUT).
    pub fn priority(&self) -> String {
        let p = cdb()
            .and_then(|d| d.getfield(&self.name, "priority"))
            .unwrap_or_default();
        super::priority::map(&p)
    }

    /// AUTOLOAD field access — config field, else template field.
    pub fn field(&self, field: &str) -> Option<String> {
        if let Some(v) = cdb().and_then(|d| d.getfield(&self.name, field)) {
            return Some(v);
        }
        self.template().and_then(|t| t.field(field))
    }

    /// `_expand_vars` — ${var} substitution; `\${` escapes.
    pub fn expand_vars(&self, text: &str) -> String {
        let mut result = String::new();
        let mut rest = text;
        loop {
            // find leftmost VALID ${...} match
            let bytes = rest.as_bytes();
            let mut found: Option<(usize, usize, bool)> = None; // (dollar, name_end, escaped)
            let mut scan = 0;
            while scan + 1 < bytes.len() {
                if bytes[scan] == b'$' && bytes[scan + 1] == b'{' {
                    // preceding char backslash → escaped
                    let escaped = scan > 0 && bytes[scan - 1] == b'\\';
                    // find '}' with no braces inside name
                    let mut j = scan + 2;
                    let mut valid = false;
                    while j < bytes.len() {
                        match bytes[j] {
                            b'}' => {
                                valid = j > scan + 2;
                                break;
                            }
                            b'{' => break,
                            _ => j += 1,
                        }
                    }
                    if valid {
                        found = Some((scan, j, escaped));
                        break;
                    }
                }
                scan += 1;
            }
            let (dpos, nend, escaped) = match found {
                Some(f) => f,
                None => break,
            };
            result.push_str(&rest[..dpos]);
            if escaped {
                // literal ${name}
                result.push_str(&rest[dpos..=nend]);
            } else {
                let var = &rest[dpos + 2..nend];
                if let Some(val) = cdb().and_then(|d| d.getvariable(&self.name, var)) {
                    result.push_str(&val);
                }
            }
            rest = &rest[nend + 1..];
        }
        result.push_str(rest);
        result
    }

    fn template_or_die(&self, method: &str, line: u32) -> Rc<template::Template> {
        match self.template() {
            Some(t) => t,
            None => cant_call_template(method, line),
        }
    }

    pub fn description(&self) -> String {
        let t = self.template_or_die("description", 94);
        self.expand_vars(&t.field("description").unwrap_or_default())
    }

    pub fn extended_description(&self) -> String {
        let t = self.template_or_die("extended_description", 100);
        self.expand_vars(&t.field("extended_description").unwrap_or_default())
    }

    pub fn choices(&self) -> String {
        let t = self.template_or_die("choices", 107);
        self.expand_vars(&t.field("choices").unwrap_or_default())
    }

    pub fn choices_split(&self) -> Vec<String> {
        split_items(&self.choices())
    }

    /// `value` getter — Option (undef) when no config value and no
    /// template. Perl `value()` returns undef in that case.
    pub fn value_opt(&self) -> Option<String> {
        if let Some(v) = cdb().and_then(|d| d.getfield(&self.name, "value")) {
            return Some(v);
        }
        if let Some(t) = self.template() {
            return t.field("default");
        }
        None
    }

    /// `value` in string context — undef becomes ''.
    pub fn value(&self) -> String {
        self.value_opt().unwrap_or_default()
    }

    /// `value($v)` setter — returns driver result.
    pub fn set_value_opt(&self, value: Option<&str>) -> Option<String> {
        cdb().and_then(|d| d.setfield_opt(&self.name, "value", value))
    }

    pub fn set_value(&self, value: &str) {
        let _ = self.set_value_opt(Some(value));
    }

    pub fn value_split(&self) -> Vec<String> {
        split_items(&self.value())
    }

    /// `flag($flag)` / `flag($flag,$value)` — isdefault inverts seen.
    /// Returns the perl return value (Some = defined).
    pub fn flag_call(&self, flag: &str, value: Option<&str>) -> Option<String> {
        if flag == "isdefault" {
            if let Some(v) = value {
                let inv = if v == "true" { "false" } else { "true" };
                self.set_flag_raw("seen", inv);
            }
            let seen = cdb()
                .and_then(|d| d.getflag(&self.name, "seen"))
                .unwrap_or_default();
            return Some(if seen == "true" {
                "false".to_string()
            } else {
                "true".to_string()
            });
        }
        match value {
            Some(v) => cdb().and_then(|d| d.setflag(&self.name, flag, v)),
            None => cdb().and_then(|d| d.getflag(&self.name, flag)),
        }
    }

    /// `flag($flag)` getter convenience.
    pub fn flag(&self, flag: &str) -> Option<String> {
        self.flag_call(flag, None)
    }

    /// `flag($flag,$value)` setter convenience.
    pub fn set_flag(&self, flag: &str, value: &str) {
        let _ = self.flag_call(flag, Some(value));
    }

    fn set_flag_raw(&self, flag: &str, value: &str) {
        if let Some(d) = cdb() {
            d.setflag(&self.name, flag, value);
        }
    }

    /// AUTOLOAD setter — `config->setfield(name, field, value)`.
    pub fn set_field(&self, field: &str, value: &str) {
        if let Some(d) = cdb() {
            d.setfield(&self.name, field, value);
        }
    }

    /// AUTOLOAD setter with undef-able value.
    pub fn set_field_opt(&self, field: &str, value: Option<&str>) {
        if let Some(d) = cdb() {
            d.setfield_opt(&self.name, field, value);
        }
    }

    /// `variable($var,$val)` setter — returns driver result.
    pub fn variable_set(&self, var: &str, value: &str) -> Option<String> {
        cdb().and_then(|d| d.setvariable(&self.name, var, value))
    }

    pub fn variable(&self, var: &str) -> Option<String> {
        cdb().and_then(|d| d.getvariable(&self.name, var))
    }
}
