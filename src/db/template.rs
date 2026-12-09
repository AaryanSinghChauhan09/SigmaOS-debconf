//! `Debconf::Template` — template objects backed by the templates db.

use super::{config, Driver};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    /// `%template` package global.
    static TEMPLATES: RefCell<HashMap<String, Rc<Template>>> = RefCell::new(HashMap::new());
    /// `$Debconf::Template::i18n`.
    static I18N: RefCell<bool> = const { RefCell::new(false) };
}

pub struct Template {
    pub name: String,
}

pub fn set_i18n(v: bool) {
    I18N.with(|i| *i.borrow_mut() = v);
}

/// `_getlocalelist` — strip @charset, split lang_territory.
fn localelist(locale: &str) -> Vec<String> {
    // $locale =~ s/(@[^.]+)//; then split on _ or -
    let nocharset = locale.split('@').next().unwrap_or("");
    let mut parts: Vec<String> = nocharset
        .split(['_', '-'])
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();
    // perl pushes progressively shorter prefixes? _getlocalelist
    // returns list built from lang/territory — returns e.g.
    // ("en","en_us") variants. Simplify: full then lang-only.
    if parts.len() > 1 {
        let lang = parts[0].clone();
        parts.push(lang);
    }
    parts
}

/// `_getlangs` — LANGUAGE env list + setlocale(LC_MESSAGES).
fn langs() -> Vec<String> {
    let mut langs = Vec::new();
    if let Ok(lang_env) = std::env::var("LANGUAGE") {
        for l in lang_env.split(':') {
            langs.extend(localelist(l));
        }
    }
    // setlocale(LC_MESSAGES): LC_ALL > LC_MESSAGES > LANG
    let loc = std::env::var("LC_ALL")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|v| !v.is_empty()))
        .or_else(|| std::env::var("LANG").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "C".to_string());
    langs.extend(localelist(&loc));
    langs
}

fn tdb() -> Option<Rc<dyn Driver>> {
    super::templates_db()
}

/// perl `Can't call method "$m" on an undefined value at FILE line N.`
fn cant_call(method: &str, line: u32) -> ! {
    eprintln!(
        "Can't call method \"{}\" on an undefined value at /usr/share/perl5/Debconf/Template.pm line {}.",
        method, line
    );
    std::process::exit(255);
}

impl Template {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `Template::fields` — driver field list.
    pub fn fields(&self) -> Vec<String> {
        tdb().map(|d| d.fields(&self.name)).unwrap_or_default()
    }

    /// `Template::get` — cached object or fresh if db has the template.
    pub fn get(name: &str) -> Option<Rc<Template>> {
        Self::get_opt(Some(name))
    }

    /// `Template::get` with a possibly-undef name — perl warns at
    /// Template.pm:87 (`exists` on undef key) and Cache.pm:41 twice
    /// (exists + hash element on undef $item), then returns undef.
    pub fn get_opt(name: Option<&str>) -> Option<Rc<Template>> {
        let name = match name {
            Some(n) => n,
            None => {
                eprintln!(
                    "Use of uninitialized value $template in exists at /usr/share/perl5/Debconf/Template.pm line 87."
                );
                eprintln!(
                    "Use of uninitialized value $item in exists at /usr/share/perl5/Debconf/DbDriver/Cache.pm line 41."
                );
                eprintln!(
                    "Use of uninitialized value $item in hash element at /usr/share/perl5/Debconf/DbDriver/Cache.pm line 41."
                );
                return None;
            }
        };
        if let Some(t) = TEMPLATES.with(|t| t.borrow().get(name).cloned()) {
            return Some(t);
        }
        let exists = tdb().map(|d| d.exists(name)).unwrap_or(false);
        if !exists {
            return None;
        }
        let t = Rc::new(Template {
            name: name.to_string(),
        });
        TEMPLATES.with(|m| {
            m.borrow_mut().insert(name.to_string(), t.clone());
        });
        Some(t)
    }

    /// AUTOLOAD field getter — i18n-aware template field lookup.
    pub fn field(&self, field: &str) -> Option<String> {
        let db = tdb()?;
        let want_i18n = I18N.with(|i| *i.borrow()) && config::c_values_value() != "true";
        let ls = langs();
        if want_i18n && !ls.is_empty() {
            for lang0 in &ls {
                let lang = if lang0 == "c" { "en" } else { lang0.as_str() };
                if let Some(v) = db.getfield(&self.name, &format!("{}-{}", field, lang)) {
                    return Some(v);
                }
                // encoding variants field-lang.enc — skipped (charmap off)
                if lang == "en" {
                    break;
                }
            }
        } else if !want_i18n && !field.to_ascii_lowercase().ends_with("-c") {
            if let Some(v) = db.getfield(&self.name, &format!("{}-c", field)) {
                return Some(v);
            }
        }
        if let Some(v) = db.getfield(&self.name, field) {
            return Some(v);
        }
        if field.contains('-') {
            let plain = field.split('-').next().unwrap_or(field);
            if let Some(v) = db.getfield(&self.name, plain) {
                return Some(v);
            }
            return Some(String::new());
        }
        Some(String::new())
    }

    /// AUTOLOAD setter — `templates->setfield(name, field, value)`.
    pub fn set_field(&self, field: &str, value: &str) {
        if let Some(d) = tdb() {
            d.setfield(&self.name, field, value);
        }
    }

    /// `Template::new` — create template + owning question.
    /// perl dies on empty name/type; owner defaults to 'unknown'.
    pub fn new(name: &str, owner: &str, typ: &str) -> Option<Rc<Template>> {
        if name.is_empty() {
            eprintln!(
                "no template name specified at /usr/share/perl5/Debconf/Template.pm line 34."
            );
            std::process::exit(255);
        }
        if typ.is_empty() {
            eprintln!(
                "no template type specified at /usr/share/perl5/Debconf/Template.pm line 36."
            );
            std::process::exit(255);
        }
        let owner = if owner.is_empty() { "unknown" } else { owner };
        let templates = tdb()?;
        let configdb = super::config_db()?;
        if templates.exists(name) && !templates.owners(name).is_empty() {
            if configdb.exists(name) {
                if let Some(q) = super::question::Question::get(name) {
                    q.addowner(owner, typ);
                }
            } else {
                let q = super::question::Question::new(name.to_string(), owner, typ)
                    .unwrap_or_else(|| cant_call("template", 45));
                q.template_set(Some(name));
            }
            // repair missing questions
            for question in templates.owners(name) {
                if super::question::Question::get(&question).is_none() {
                    super::driver::warn(&[format!(
                        "warning: possible database corruption. Will attempt to repair by adding back missing question {}.",
                        question
                    )]);
                    let newq = super::question::Question::new(question.clone(), owner, typ)
                        .unwrap_or_else(|| cant_call("template", 54));
                    newq.template_set(Some(name));
                }
            }
            let t = Rc::new(Template {
                name: name.to_string(),
            });
            TEMPLATES.with(|m| {
                m.borrow_mut().insert(name.to_string(), t.clone());
            });
            return Some(t);
        }
        if configdb.exists(name) {
            if let Some(q) = super::question::Question::get(name) {
                q.addowner(owner, typ);
            }
        } else {
            let q = super::question::Question::new(name.to_string(), owner, typ)
                .unwrap_or_else(|| cant_call("template", 74));
            q.template_set(Some(name));
        }
        templates.addowner(name, name, typ)?;
        templates.setfield(name, "type", typ);
        let t = Rc::new(Template {
            name: name.to_string(),
        });
        TEMPLATES.with(|m| {
            m.borrow_mut().insert(name.to_string(), t.clone());
        });
        Some(t)
    }

    /// `Template::load` — parse a templates file (822 paragraphs).
    /// Returns Vec<(field, value, extended)>. Used by debconf-loadtemplate.
    pub fn load_file(path: &str) -> Result<Vec<(String, String, String)>, String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {}", path, e))?;
        Ok(load_records(&data))
    }
}

/// Parse template file content into field records (perl `load`).
pub fn load_records(data: &[u8]) -> Vec<(String, String, String)> {
    // paragraph mode: split on blank lines
    let text = String::from_utf8_lossy(data);
    let mut out = Vec::new();
    for para in text.split("\n\n") {
        let mut fields: Vec<(String, String, String)> = Vec::new();
        let mut cur_field = String::new();
        let mut cur_value = String::new();
        let mut cur_ext = String::new();
        let mut in_field = false;
        for line in para.lines() {
            if line.starts_with(' ') || line.starts_with('\t') {
                if in_field {
                    cur_ext.push('\n');
                    cur_ext.push_str(line);
                }
                continue;
            }
            if in_field {
                fields.push((
                    cur_field.clone(),
                    cur_value.clone(),
                    cur_ext.trim_end_matches('\n').to_string(),
                ));
            }
            if let Some((f, v)) = line.split_once(':') {
                cur_field = f.trim().to_string();
                cur_value = v.trim().to_string();
                cur_ext.clear();
                in_field = true;
            } else {
                in_field = false;
            }
        }
        if in_field {
            fields.push((
                cur_field,
                cur_value,
                cur_ext.trim_end_matches('\n').to_string(),
            ));
        }
        // emit Template: field + extended_ variants like perl %data
        let mut emitted = false;
        for (f, v, ext) in fields {
            if f.is_empty() {
                continue;
            }
            emitted = true;
            out.push((f.clone(), v.clone(), ext.clone()));
            if !ext.is_empty() {
                out.push((format!("extended_{}", f), v, ext));
            }
        }
        let _ = emitted;
    }
    out
}
