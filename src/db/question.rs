//! `Debconf::Question` — question objects backed by the config db.

use super::{template, Driver};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    /// `%question` package global.
    static QUESTIONS: RefCell<HashMap<String, Rc<Question>>> = RefCell::new(HashMap::new());
}

pub struct Question {
    pub name: String,
}

fn cdb() -> Option<Rc<dyn Driver>> {
    super::config_db()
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
        let q = Rc::new(Question { name: name.clone() });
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

    pub fn template(&self) -> Option<Rc<template::Template>> {
        self.template_name()
            .and_then(|n| template::Template::get(&n))
    }

    pub fn set_template(&self, name: Option<String>) {
        let db = match cdb() {
            Some(d) => d,
            None => return,
        };
        let old = db.getfield(&self.name, "template");
        let new = name.clone().unwrap_or_default();
        if old.as_deref() != Some(new.as_str()) || (old.is_none() && name.is_some()) {
            if let Some(o) = &old {
                if !o.is_empty() {
                    if let Some(t) = super::templates_db() {
                        t.removeowner(o, &self.name);
                    }
                }
            }
            match &name {
                Some(n) => {
                    db.setfield(&self.name, "template", n);
                    if let Some(t) = super::templates_db() {
                        let typ = t.getfield(n, "type").unwrap_or_default();
                        t.addowner(n, &self.name, &typ);
                    }
                }
                None => {
                    db.removefield(&self.name, "template");
                }
            }
        }
    }

    pub fn addowner(&self, owner: &str, typ: &str) {
        if let Some(d) = cdb() {
            d.addowner(&self.name, owner, typ);
        }
    }

    pub fn removeowner(&self, owner: &str) {
        if let Some(d) = cdb() {
            let tpl = d.getfield(&self.name, "template");
            if let (Some(tpl), Some(tdb)) = (tpl, super::templates_db()) {
                if !tpl.is_empty() {
                    tdb.removeowner(&tpl, &self.name);
                }
            }
            d.removeowner(&self.name, owner);
        }
    }

    pub fn owners(&self) -> Vec<String> {
        cdb().map(|d| d.owners(&self.name)).unwrap_or_default()
    }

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

    /// `_expand_vars` — ${var} substitution from question variables.
    pub fn expand_vars(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(idx) = rest.find("${") {
            out.push_str(&rest[..idx]);
            let after = &rest[idx + 2..];
            match after.find('}') {
                Some(end) => {
                    let var = &after[..end];
                    let val = cdb()
                        .and_then(|d| d.getvariable(&self.name, var))
                        .unwrap_or_default();
                    out.push_str(&val);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push_str(&rest[idx..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    pub fn description(&self) -> String {
        self.template()
            .and_then(|t| t.field("description"))
            .map(|d| self.expand_vars(&d))
            .unwrap_or_default()
    }

    pub fn extended_description(&self) -> String {
        self.template()
            .and_then(|t| t.field("extended_description"))
            .map(|d| self.expand_vars(&d))
            .unwrap_or_default()
    }

    pub fn choices(&self) -> String {
        self.template()
            .and_then(|t| t.field("choices"))
            .map(|d| self.expand_vars(&d))
            .unwrap_or_default()
    }

    /// `choices_split` — split on ', ' respecting escapes? perl splits
    /// on /,\s+/ roughly; keep simple split on ", ".
    pub fn choices_split(&self) -> Vec<String> {
        self.choices()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    }

    /// `value` — config 'value' field, else template default.
    pub fn value(&self) -> String {
        if let Some(v) = cdb().and_then(|d| d.getfield(&self.name, "value")) {
            return v;
        }
        self.template()
            .and_then(|t| t.field("default"))
            .unwrap_or_default()
    }

    pub fn value_split(&self) -> Vec<String> {
        // perl value_split: for multiselect splits on ', ' after
        // unescaping? Keep aligned with choices_split.
        self.value()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    }

    /// `flag($flag)` — config flags{flag} or template flag fallback.
    pub fn flag(&self, flag: &str) -> Option<String> {
        if let Some(v) = cdb().and_then(|d| d.getflag(&self.name, flag)) {
            return Some(v);
        }
        self.template().and_then(|t| t.field(flag))
    }

    /// `flag($flag, $value)` setter — isdefault maps onto seen inverted.
    pub fn set_flag(&self, flag: &str, value: &str) {
        if flag == "isdefault" {
            let v = if value == "true" { "false" } else { "true" };
            self.set_flag_raw("seen", v);
            return;
        }
        self.set_flag_raw(flag, value);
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

    /// `$question->value($v)` — AUTOLOAD → setfield 'value'.
    pub fn set_value(&self, value: &str) {
        self.set_field("value", value);
    }

    pub fn variable(&self, var: &str) -> Option<String> {
        cdb().and_then(|d| d.getvariable(&self.name, var))
    }
}
