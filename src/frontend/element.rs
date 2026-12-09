//! `Debconf::Element` and per-frontend element classes.
//!
//! perl resolves `Debconf::Element::<Frontend>::<Ucfirst(type)>`;
//! mixin bases (Element::Select/Multiselect, Element::Noninteractive,
//! Teletype::Text) collapse into per-(kind,type) method dispatch here.

use super::encoding::{self, width, wrap};
use super::frontend::{question_type, ucfirst, DialogRet, Frontend};
use super::{debug, gettext};
use crate::db::config as dbconf;
use crate::db::question::Question;
use crate::db::template;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};
use std::rc::Rc;

/// `Debconf::Element` — AUTOLOAD fields question/frontend/markseen/
/// value plus Progress element fields.
pub struct Element {
    pub question: Rc<Question>,
    /// elementtype of the owning frontend ('Teletype', 'Dialog', ...).
    pub kind: &'static str,
    /// `markseen` — perl '' or 1.
    pub markseen: bool,
    /// `value` — AUTOLOAD field, undef until set.
    pub value: RefCell<Option<String>>,
    /// Progress-element fields (_info/_lines/_columns/last/
    /// progress_min/max/cur) as strings like perl's hash.
    pub extra: RefCell<HashMap<String, String>>,
    /// `_info` — question object.
    pub info_q: RefCell<Option<Rc<Question>>>,
    /// Dialog progress `_lines`/`_columns`/`last` numeric cells.
    pub lines: Cell<i64>,
    pub columns: Cell<i64>,
    pub last: Cell<i64>,
    pub pmin: RefCell<String>,
    pub pmax: RefCell<String>,
    pub pcur: RefCell<String>,
}

impl Element {
    pub fn new(question: Rc<Question>, kind: &'static str) -> Rc<RefCell<Element>> {
        Rc::new(RefCell::new(Element {
            question,
            kind,
            markseen: false,
            value: RefCell::new(None),
            extra: RefCell::new(HashMap::new()),
            info_q: RefCell::new(None),
            lines: Cell::new(0),
            columns: Cell::new(0),
            last: Cell::new(0),
            pmin: RefCell::new(String::new()),
            pmax: RefCell::new(String::new()),
            pcur: RefCell::new(String::new()),
        }))
    }

    pub fn new_progress(question: Rc<Question>, kind: &'static str) -> Rc<RefCell<Element>> {
        Self::new(question, kind)
    }

    /// AUTOLOAD `value` getter.
    pub fn get_value(&self) -> Option<String> {
        self.value.borrow().clone()
    }
    /// AUTOLOAD `value` setter.
    pub fn set_value_opt(&self, v: Option<&str>) {
        *self.value.borrow_mut() = v.map(|s| s.to_string());
    }
    pub fn set_value(&self, v: &str) {
        self.set_value_opt(Some(v));
    }

    pub fn set_extra(&self, k: &str, v: &str) {
        self.extra.borrow_mut().insert(k.to_string(), v.to_string());
    }
    pub fn extra_str(&self, k: &str) -> String {
        self.extra.borrow().get(k).cloned().unwrap_or_default()
    }
    pub fn extra_i64(&self, k: &str) -> i64 {
        self.extra_str(k).parse().unwrap_or(0)
    }

    // ---- visible ----

    /// `visible` — per (kind, qtype) dispatch.
    pub fn visible(&self) -> bool {
        let kind = self.kind;
        let qtype = question_type(&self.question);
        match kind {
            "Noninteractive" => false, // Element::Noninteractive::visible → undef
            "Teletype" | "Readline" | "Text" => match qtype.as_str() {
                "note" => dbconf::terse() == "false",
                "select" => self.question.choices_split().len() > 1,
                "multiselect" => !self.question.choices_split().is_empty(),
                _ => true,
            },
            "Dialog" | "Editor" => match qtype.as_str() {
                "select" => self.question.choices_split().len() > 1,
                "multiselect" => !self.question.choices_split().is_empty(),
                _ => true,
            },
            "Passthrough" => match qtype.as_str() {
                "select" => self.question.choices_split().len() > 1,
                "multiselect" => !self.question.choices_split().is_empty(),
                _ => true,
            },
            _ => true,
        }
    }

    // ---- translate helpers (Element::Select / ::Multiselect) ----

    /// `translate_default` (Select) — localized default choice.
    pub fn translate_default_select(&self) -> String {
        let choices = self.question.choices_split();
        template::set_i18n(false);
        let choices_c = self.question.choices_split();
        template::set_i18n(true);
        let c_default = self.question.value();
        for (x, ch) in choices.iter().enumerate() {
            if choices_c.get(x).map(|s| s.as_str()) == Some(c_default.as_str()) {
                return ch.clone();
            }
        }
        String::new()
    }

    /// `translate_default` (Multiselect) — localized default list.
    pub fn translate_default_multi(&self) -> Vec<String> {
        let choices = self.question.choices_split();
        template::set_i18n(false);
        let choices_c = self.question.choices_split();
        template::set_i18n(true);
        let mut ret = Vec::new();
        for c_default in self.question.value_split() {
            for (x, ch) in choices.iter().enumerate() {
                if choices_c.get(x).map(|s| s.as_str()) == Some(c_default.as_str()) {
                    ret.push(ch.clone());
                }
            }
        }
        ret
    }

    /// `translate_to_C` — localized choice → C choice.
    /// perl: `return $choices_c[$x] if $choices[$x] eq $value`.
    pub fn translate_to_c(&self, value: &str) -> String {
        let choices = self.question.choices_split();
        template::set_i18n(false);
        let choices_c = self.question.choices_split();
        template::set_i18n(true);
        for (x, ch) in choices.iter().enumerate() {
            if ch == value {
                return choices_c.get(x).cloned().unwrap_or_default();
            }
        }
        debug(
            "developer",
            &[gettext(&format!(
                "Input value, \"{}\" not found in C choices! This should never happen. Perhaps the templates were incorrectly localized.",
                value
            ))],
        );
        String::new()
    }

    /// `translate_to_C_uni` — unicode compare variant.
    /// perl: `return $choices_c[$x] if to_Unicode($choices[$x]) eq $value`.
    pub fn translate_to_c_uni(&self, value: &str) -> String {
        let choices = self.question.choices_split();
        template::set_i18n(false);
        let choices_c = self.question.choices_split();
        template::set_i18n(true);
        for (x, ch) in choices.iter().enumerate() {
            if encoding::to_unicode(ch) == value {
                return choices_c.get(x).cloned().unwrap_or_default();
            }
        }
        debug(
            "developer",
            &[gettext(&format!(
                "Input value, \"{}\" not found in C choices! This should never happen. Perhaps the templates were incorrectly localized.",
                value
            ))],
        );
        String::new()
    }

    /// `order_values` — order given C-values by template choice order.
    pub fn order_values(&self, values: &[String]) -> Vec<String> {
        let set: HashSet<&str> = values.iter().map(|s| s.as_str()).collect();
        template::set_i18n(false);
        let choices = self.question.choices_split();
        template::set_i18n(true);
        choices
            .into_iter()
            .filter(|c| set.contains(c.as_str()))
            .collect()
    }

    /// `expandabbrev` (Teletype::Select).
    pub fn expandabbrev(&self, input: &str, choices: &[String]) -> String {
        if dbconf::terse() == "false"
            && !input.is_empty()
            && input.chars().all(|c| c.is_ascii_digit())
            && input != "0"
            && input.parse::<i64>().unwrap_or(0) <= choices.len() as i64
        {
            let n = input.parse::<usize>().unwrap_or(0);
            if n >= 1 && n <= choices.len() {
                return choices[n - 1].clone();
            }
        }
        // exact match
        for c in choices {
            if c == input {
                return c.clone();
            }
        }
        let mut matches: Vec<&String> = choices.iter().filter(|c| c.starts_with(input)).collect();
        if matches.len() == 1 {
            return matches.remove(0).clone();
        }
        if matches.is_empty() {
            for c in choices {
                if c.to_lowercase() == input.to_lowercase() {
                    return c.clone();
                }
            }
            matches = choices
                .iter()
                .filter(|c| c.to_lowercase().starts_with(&input.to_lowercase()))
                .collect();
            if matches.len() == 1 {
                return matches.remove(0).clone();
            }
        }
        String::new()
    }

    /// `printlist` (Teletype::Select) — columnar choice display.
    pub fn printlist(&self, fe: &mut Frontend, choices: &[String]) {
        let width_avail = fe.screenwidth;
        let mut choice_min = choices.first().map(|s| s.len()).unwrap_or(0);
        for c in choices {
            if c.len() < choice_min {
                choice_min = c.len();
            }
        }
        let nchoices = choices.len();
        let denom = 2 + nchoices.to_string().len() + 2 + choice_min;
        let mut max_cols = if denom > 0 {
            (width_avail / denom as i64) - 1
        } else {
            -1
        };
        if max_cols > (nchoices as i64 - 1) {
            max_cols = nchoices as i64 - 1;
        }
        let mut num_cols = max_cols;
        let mut max_lines = 0i64;
        let mut col_width: Vec<i64> = Vec::new();
        'column: while num_cols >= 0 {
            col_width.clear();
            // perl: ceil(($#choices + 1) / ($num_cols + 1)) = ceil(n/(cols+1))
            max_lines = (nchoices as i64 + num_cols) / (num_cols + 1);
            if max_lines * (num_cols + 1) < nchoices as i64 {
                max_lines += 1;
            }
            // ceil(($#choices+1)/$max_lines)-1 < $num_cols → next
            let need = {
                let d = (nchoices as i64 + max_lines - 1) / max_lines.max(1);
                d - 1
            };
            if need < num_cols {
                num_cols -= 1;
                continue 'column;
            }
            for choice in 1..=nchoices {
                let choice_length =
                    2 + nchoices.to_string().len() as i64 + 2 + choices[choice - 1].len() as i64;
                let current_col = ((choice as i64 + max_lines - 1) / max_lines.max(1)) - 1;
                let idx = current_col.max(0) as usize;
                if idx >= col_width.len() {
                    col_width.resize(idx + 1, 0);
                }
                if col_width[idx] == 0 || choice_length > col_width[idx] {
                    col_width[idx] = choice_length;
                    if col_width.iter().sum::<i64>() > width_avail {
                        num_cols -= 1;
                        continue 'column;
                    }
                }
            }
            break;
        }
        if num_cols < 0 {
            num_cols = 0;
        }
        // emit rows
        let mut output: Vec<String> = Vec::new();
        let mut line = 0usize;
        let mut max_len = 0usize;
        let mut col = 0i64;
        for (choice, c) in choices.iter().enumerate() {
            let entry = format!("  {}. {}", choice + 1, c);
            while output.len() <= line {
                output.push(String::new());
            }
            output[line].push_str(&entry);
            if output[line].len() > max_len {
                max_len = output[line].len();
            }
            line += 1;
            if line >= max_lines as usize {
                if col != num_cols {
                    for l in output.iter_mut() {
                        while l.len() < max_len {
                            l.push(' ');
                        }
                    }
                }
                line = 0;
                max_len = 0;
                col += 1;
            }
        }
        for l in output.iter_mut() {
            while l.ends_with(' ') {
                l.pop();
            }
        }
        for l in output {
            fe.display_nowrap(&l);
        }
    }

    /// `expand_ranges` (Teletype::Multiselect).
    fn expand_ranges(items: &[String]) -> Vec<String> {
        let mut acc = Vec::new();
        for item in items {
            if let Some((b, e)) = parse_range(item) {
                for i in b..=e {
                    acc.push(i.to_string());
                }
            } else {
                acc.push(item.clone());
            }
        }
        acc
    }

    // ---- show ----

    /// `show` — per (kind, qtype) dispatch on the ELEMENT's class
    /// (Debconf::Element::<kind>::<Type>::show), not the frontend's.
    /// `fe` is the frontend object the element is attached to.
    pub fn show(&mut self, fe: &mut Frontend) {
        let kind = self.kind;
        let qtype = question_type(&self.question);
        match (kind, qtype.as_str()) {
            // ---------- Noninteractive ----------
            ("Noninteractive", "select") => {
                // Noninteractive::Select::show
                template::set_i18n(false);
                let mut choices = self.question.choices_split();
                template::set_i18n(true);
                let value = self.question.value();
                let inlist = choices.contains(&value);
                if !inlist {
                    if !choices.is_empty() {
                        self.set_value(&choices.remove(0));
                    } else {
                        self.set_value("");
                    }
                } else {
                    self.set_value(&value);
                }
            }
            ("Noninteractive", "text") => {
                self.set_value("");
            }
            ("Noninteractive", "error") => {
                // Noninteractive::Error::show
                if self.question.flag("seen").as_deref() != Some("true") {
                    self.sendmail(
                        fe,
                        &gettext(
                            "Debconf is not confident this error message was displayed, so it mailed it to you.",
                        ),
                    );
                    fe.display(&format!(
                        "{}\n\n{}\n",
                        self.question.description(),
                        self.question.extended_description()
                    ));
                }
                self.set_value("");
            }
            ("Noninteractive", _) => {
                // Element::Noninteractive::show — value = default
                let default = self.question.value();
                self.set_value(&default);
            }
            // ---------- Teletype family ----------
            ("Teletype", "boolean") => self.show_teletype_boolean(fe),
            ("Teletype", "string") => self.show_teletype_string(fe),
            ("Teletype", "password") => self.show_teletype_password(fe),
            ("Teletype", "select") => self.show_teletype_select(fe),
            ("Teletype", "multiselect") => self.show_teletype_multiselect(fe),
            ("Teletype", "text") | ("Teletype", "error") => {
                // Text::show (Error inherits Teletype::Text)
                fe.display(&format!(
                    "{}\n\n{}\n",
                    self.question.description(),
                    self.question.extended_description()
                ));
                self.set_value("");
            }
            ("Teletype", "note") => {
                fe.display(&format!(
                    "{}\n\n{}\n",
                    self.question.description(),
                    self.question.extended_description()
                ));
                self.set_value("");
            }
            // ---------- Dialog ----------
            ("Dialog", "boolean") => self.show_dialog_boolean(fe),
            ("Dialog", "string") => self.show_dialog_string(fe),
            ("Dialog", "password") => self.show_dialog_password(fe),
            ("Dialog", "select") => self.show_dialog_select(fe),
            ("Dialog", "multiselect") => self.show_dialog_multiselect(fe),
            ("Dialog", "note") | ("Dialog", "error") | ("Dialog", "text") => {
                fe.showtext(
                    &self.question,
                    &format!(
                        "{}\n\n{}",
                        self.question.description(),
                        self.question.extended_description()
                    ),
                );
                self.set_value("");
            }
            // ---------- Editor ----------
            ("Editor", "boolean") => self.show_editor_boolean(fe),
            ("Editor", "select") => self.show_editor_select(fe),
            ("Editor", "multiselect") => self.show_editor_multiselect(fe),
            ("Editor", "string") | ("Editor", "password") => {
                // String::show; Password inherits String
                self.show_editor_string(fe);
            }
            ("Editor", "text") | ("Editor", "note") | ("Editor", "error") => {
                // Text::show; Note/Error inherit Text
                if let Some(ed) = fe.editor.as_mut() {
                    ed.filecontents.push_str(&format!(
                        "{}\n\n{}\n\n",
                        self.question.extended_description(),
                        self.question.description()
                    ));
                }
                self.set_value("");
            }
            ("Editor", _) => {
                // Progress/base Element::show — no-op
            }
            // ---------- Passthrough & unknown ----------
            _ => {
                // Element::show {} — no-op (Passthrough, Gnome, ...)
            }
        }
    }

    // ---- Noninteractive::Error::sendmail ----

    fn sendmail(&self, fe: &Frontend, footer: &str) {
        if dbconf::admin_email().is_empty() {
            return;
        }
        if !super::frontend::path_find("mail") {
            return;
        }
        debug("user", &["mailing a note".to_string()]);
        let title = format!(
            "{}: {} -- {}",
            gettext("Debconf"),
            fe.title,
            self.question.description()
        );
        let email = dbconf::admin_email();
        let body = if !self.question.extended_description().is_empty() {
            self.question.extended_description()
        } else {
            self.question.description()
        };
        let hostname = Command::new("hostname")
            .arg("-f")
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let mut text = format!("{}\n\n", text_wrap(&body, 75));
        text.push_str(&format!(
            "-- \n{}",
            gettext(&format!("Debconf, running at {}", hostname))
        ));
        if !footer.is_empty() {
            text.push_str(&format!("[ {} ]\n", text_wrap(footer, 75)));
        }
        let _ = Command::new("mail")
            .arg("-s")
            .arg(&title)
            .arg(&email)
            .stdin(Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                if let Some(mut i) = c.stdin.take() {
                    use std::io::Write;
                    let _ = i.write_all(text.as_bytes());
                }
                c.wait()
            });
        self.question.set_flag("seen", "true");
    }

    // ---- Teletype element shows ----

    fn show_teletype_boolean(&mut self, fe: &mut Frontend) {
        let y = gettext("yes");
        let n = gettext("no");
        fe.display(&format!("{}\n", self.question.extended_description()));
        let mut default = self.question.value();
        if default == "true" {
            default = y.clone();
        } else if default == "false" {
            default = n.clone();
        }
        let mut description = self.question.description();
        if dbconf::terse() == "false" {
            description.push_str(&format!(" [{}]", [y.clone(), n.clone()].join("/")));
        }
        let value;
        let mut yy = y.clone();
        let mut nn = n.clone();
        loop {
            let resp = fe.prompt(&description, &default, &[y.clone(), n.clone()]);
            let input = match resp {
                Some(r) => r,
                None => return,
            };
            if !yy.is_empty() && !nn.is_empty() && yy.chars().next() != nn.chars().next() {
                yy = yy.chars().next().unwrap().to_string();
                nn = nn.chars().next().unwrap().to_string();
            }
            let lower = input.to_lowercase();
            if lower.starts_with(&yy.to_lowercase()) && !yy.is_empty() {
                // perl /^\Q$y\E/i — y already shortened
                value = "true".to_string();
                break;
            } else if lower.starts_with(&nn.to_lowercase()) && !nn.is_empty() {
                value = "false".to_string();
                break;
            } else if lower.starts_with('y') {
                value = "true".to_string();
                break;
            } else if lower.starts_with('n') {
                value = "false".to_string();
                break;
            }
        }
        fe.display("\n");
        self.set_value(&value);
    }

    fn show_teletype_string(&mut self, fe: &mut Frontend) {
        fe.display(&format!("{}\n", self.question.extended_description()));
        let default = self.question.value();
        let value = fe.prompt(&self.question.description(), &default, &[]);
        let value = match value {
            Some(v) => v,
            None => return,
        };
        fe.display("\n");
        self.set_value(&value);
    }

    fn show_teletype_password(&mut self, fe: &mut Frontend) {
        fe.display(&format!("{}\n", self.question.extended_description()));
        let default = self.question.value();
        let value =
            fe.prompt_password(&self.question.description(), &default, Some(&self.question));
        let value = match value {
            Some(v) => v,
            None => return,
        };
        let value = if value.is_empty() { default } else { value };
        fe.display("\n");
        self.set_value(&value);
    }

    fn show_teletype_select(&mut self, fe: &mut Frontend) {
        let default = self.translate_default_select();
        let choices = self.question.choices_split();
        let mut completions = choices.clone();
        fe.display(&format!("{}\n", self.question.extended_description()));
        let mut def = default.clone();
        if dbconf::terse() == "false" {
            for (i, c) in choices.iter().enumerate() {
                if *c == default {
                    def = (i + 1).to_string();
                    break;
                }
            }
            self.printlist(fe, &choices);
            fe.display("\n");
            for i in 1..=choices.len() {
                completions.push(i.to_string());
            }
        }
        let mut expanded;
        loop {
            let resp = fe.prompt(
                &self.question.description(),
                if def.is_empty() { "" } else { &def },
                &completions,
            );
            let raw = match resp {
                Some(v) => v,
                None => return,
            };
            expanded = self.expandabbrev(&raw, &choices);
            if !expanded.is_empty() {
                break;
            }
        }
        fe.display("\n");
        self.set_value(&self.translate_to_c(&expanded));
    }

    fn show_teletype_multiselect(&mut self, fe: &mut Frontend) {
        let none_of_the_above = gettext("none of the above");
        let choices = self.question.choices_split();
        let value_map: HashSet<String> = self.translate_default_multi().into_iter().collect();
        // promptdefault only set by Readline::Stub — never here.
        let _ = &none_of_the_above;
        let mut completions = choices.clone();
        let mut choicenum: HashMap<String, usize> = HashMap::new();
        for (i, c) in choices.iter().enumerate() {
            choicenum.insert(c.clone(), i + 1);
        }
        fe.display(&format!("{}\n", self.question.extended_description()));
        let default = if dbconf::terse() == "false" {
            self.printlist(fe, &choices);
            fe.display(&format!(
                "\n({}).\n",
                gettext("Enter the items or ranges you want to select, separated by spaces.")
            ));
            // perl pushes "1..@choices" as strings via completions
            for i in 1..=choices.len() {
                completions.push(i.to_string());
            }
            choices
                .iter()
                .filter(|c| value_map.contains(*c))
                .map(|c| choicenum.get(c).unwrap_or(&0).to_string())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            choices
                .iter()
                .filter(|c| value_map.contains(*c))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut selected: Vec<String>;
        loop {
            let resp = fe.prompt(&self.question.description(), &default, &completions);
            let input = match resp {
                Some(v) => v,
                None => return,
            };
            selected = input
                .split(['\t', ' ', ','])
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
            selected = Self::expand_ranges(&selected);
            selected = selected
                .iter()
                .map(|s| self.expandabbrev(s, &choices))
                .collect();
            if selected.iter().any(|s| s.is_empty()) {
                continue;
            }
            break;
        }
        fe.display("\n");
        if selected.first().map(|s| s.as_str()) == Some(none_of_the_above.as_str()) {
            self.set_value("");
        } else {
            let sel: HashSet<String> = selected.into_iter().collect();
            let vals: Vec<String> = sel.into_iter().collect();
            let c_vals: Vec<String> = vals.iter().map(|v| self.translate_to_c(v)).collect();
            let ordered = self.order_values(&c_vals);
            self.set_value(&ordered.join(", "));
        }
    }

    // ---- Dialog element shows ----

    fn show_dialog_boolean(&mut self, fe: &mut Frontend) {
        let mut params: Vec<String> = vec!["--yesno".to_string()];
        if !fe.dashsep.is_empty() {
            params.push(fe.dashsep.clone());
        }
        let (text, lines, columns) = fe.makeprompt(&self.question, 1);
        params.push(text);
        params.push(lines.to_string());
        params.push(columns.to_string());
        if self.question.value_opt().as_deref() == Some("false") {
            params.insert(0, "--defaultno".to_string());
        }
        match fe.showdialog_pair(&self.question, &params) {
            DialogRet::Pair(ret, _value) => {
                self.set_value(if ret == 0 { "true" } else { "false" });
            }
            DialogRet::Value(_) => {}
            DialogRet::Backup => {
                let default = self.question.value_opt().unwrap_or_default();
                self.set_value(&default);
            }
        }
    }

    fn show_dialog_string(&mut self, fe: &mut Frontend) {
        let (text, lines, columns) = fe.makeprompt(&self.question, 0);
        let default = self.question.value_opt().unwrap_or_default();
        let mut params: Vec<String> = vec!["--inputbox".to_string()];
        if !fe.dashsep.is_empty() {
            params.push(fe.dashsep.clone());
        }
        params.push(text);
        params.push((lines + fe.spacer).to_string());
        params.push(columns.to_string());
        params.push(default);
        match fe.showdialog(&self.question, &params) {
            DialogRet::Value(v) => self.set_value(&v),
            DialogRet::Pair(_, v) => self.set_value(&v),
            DialogRet::Backup => {
                let d = self.question.value_opt().unwrap_or_default();
                self.set_value(&d);
            }
        }
    }

    fn show_dialog_password(&mut self, fe: &mut Frontend) {
        let (text, lines, columns) = fe.makeprompt(&self.question, 0);
        let mut params: Vec<String> = vec!["--passwordbox".to_string()];
        if !fe.dashsep.is_empty() {
            params.push(fe.dashsep.clone());
        }
        params.push(text);
        params.push((lines + fe.spacer).to_string());
        params.push(columns.to_string());
        match fe.showdialog(&self.question, &params) {
            DialogRet::Value(v) => {
                if v.is_empty() {
                    let d = self.question.value_opt().unwrap_or_default();
                    self.set_value(&d);
                } else {
                    self.set_value(&v);
                }
            }
            DialogRet::Pair(_, v) => {
                if v.is_empty() {
                    let d = self.question.value_opt().unwrap_or_default();
                    self.set_value(&d);
                } else {
                    self.set_value(&v);
                }
            }
            DialogRet::Backup => {
                let d = self.question.value_opt().unwrap_or_default();
                self.set_value(&d);
            }
        }
    }

    fn show_dialog_select(&mut self, fe: &mut Frontend) {
        let (mut text, mut lines, mut columns) = fe.makeprompt(&self.question, -2);
        let screen_lines = fe.screenheight - fe.spacer;
        let default = self.translate_default_select();
        let choices = self.question.choices_split();
        let mut params: Vec<String> = Vec::new();
        let mut menu_height = choices.len() as i64;
        if lines + choices.len() as i64 - 1 + 2 >= screen_lines {
            menu_height = screen_lines - lines - 4;
        }
        lines += menu_height + fe.spacer;
        let selectspacer = fe.selectspacer;
        let mut unellipsized: HashMap<String, String> = HashMap::new();
        for ch in &choices {
            let mut choice = fe.ellipsize(ch);
            if let Some(prev) = unellipsized.get(&choice) {
                debug(
                    "developer",
                    &[gettext(&format!(
                        "Ambiguous ellipsized choice \"{}\": \"{}\" or \"{}\".  Overflow.",
                        choice, prev, ch
                    ))],
                );
                choice = ch.clone();
            }
            unellipsized.insert(choice.clone(), ch.clone());
            params.push(choice.clone());
            params.push(String::new());
            if columns < width(&choice) + selectspacer {
                columns = width(&choice) + selectspacer;
            }
        }
        if !fe.dashsep.is_empty() {
            params.insert(0, fe.dashsep.clone());
        }
        let mut full: Vec<String> = vec![
            "--default-item".to_string(),
            default,
            "--menu".to_string(),
            text.clone(),
            lines.to_string(),
            columns.to_string(),
            menu_height.to_string(),
        ];
        full.extend(params);
        match fe.showdialog(&self.question, &full) {
            DialogRet::Value(v) => {
                if let Some(orig) = unellipsized.get(&v) {
                    let c = self.translate_to_c(orig);
                    self.set_value(&c);
                } else {
                    // perl: translate_to_C($unellipsized{$value}) —
                    // missing key → undef → translate warns+''
                    self.set_value(&self.translate_to_c(""));
                }
            }
            DialogRet::Pair(_, v) => {
                if let Some(orig) = unellipsized.get(&v) {
                    let c = self.translate_to_c(orig);
                    self.set_value(&c);
                } else {
                    self.set_value(&self.translate_to_c(""));
                }
            }
            DialogRet::Backup => {
                let d = self.question.value_opt().unwrap_or_default();
                self.set_value(&d);
            }
        }
        let _ = &mut text;
    }

    fn show_dialog_multiselect(&mut self, fe: &mut Frontend) {
        let (mut text, mut lines, mut columns) = fe.makeprompt(&self.question, -2);
        let screen_lines = fe.screenheight - fe.spacer;
        let choices = self.question.choices_split();
        let value_map: HashSet<String> = self.translate_default_multi().into_iter().collect();
        let mut menu_height = choices.len() as i64;
        if lines + choices.len() as i64 - 1 + 2 >= screen_lines {
            menu_height = screen_lines - lines - 4;
            if menu_height < 3 && choices.len() as i64 > 2 {
                fe.showtext(&self.question, &self.question.extended_description());
                let r = fe.sizetext(&self.question.description());
                text = r.0;
                lines = r.1;
                columns = r.2;
                menu_height = choices.len() as i64;
                if lines + choices.len() as i64 - 1 + 2 >= screen_lines {
                    menu_height = screen_lines - lines - 4;
                }
            }
        }
        lines += menu_height + fe.spacer;
        let selectspacer = fe.selectspacer;
        let mut params: Vec<String> = Vec::new();
        let mut unellipsized: HashMap<String, String> = HashMap::new();
        for ch in &choices {
            let mut choice = fe.ellipsize(ch);
            if let Some(prev) = unellipsized.get(&choice) {
                debug(
                    "developer",
                    &[gettext(&format!(
                        "Ambiguous ellipsized choice \"{}\": \"{}\" or \"{}\".  Overflow.",
                        choice, prev, ch
                    ))],
                );
                choice = ch.clone();
            }
            unellipsized.insert(choice.clone(), ch.clone());
            params.push(choice.clone());
            params.push(String::new());
            params.push(if value_map.contains(ch) { "on" } else { "off" }.to_string());
            if columns < width(&choice) + selectspacer {
                columns = width(&choice) + selectspacer;
            }
        }
        if !fe.dashsep.is_empty() {
            params.insert(0, fe.dashsep.clone());
        }
        let mut full: Vec<String> = vec![
            "--separate-output".to_string(),
            "--checklist".to_string(),
            text,
            lines.to_string(),
            columns.to_string(),
            menu_height.to_string(),
        ];
        full.extend(params);
        match fe.showdialog(&self.question, &full) {
            DialogRet::Value(v) => {
                if v.is_empty() {
                    // perl: defined $value → join of empty split → ''
                    self.set_value("");
                } else {
                    let c_vals: Vec<String> = v
                        .split('\n')
                        .map(|l| {
                            let orig = unellipsized.get(l).cloned().unwrap_or_default();
                            self.translate_to_c(&orig)
                        })
                        .collect();
                    let ordered = self.order_values(&c_vals);
                    self.set_value(&ordered.join(", "));
                }
            }
            DialogRet::Pair(_, v) => {
                if v.is_empty() {
                    self.set_value("");
                } else {
                    let c_vals: Vec<String> = v
                        .split('\n')
                        .map(|l| {
                            let orig = unellipsized.get(l).cloned().unwrap_or_default();
                            self.translate_to_c(&orig)
                        })
                        .collect();
                    let ordered = self.order_values(&c_vals);
                    self.set_value(&ordered.join(", "));
                }
            }
            DialogRet::Backup => {
                let d = self.question.value_opt().unwrap_or_default();
                self.set_value(&d);
            }
        }
    }

    // ---- Editor element shows ----

    fn show_editor_string(&mut self, fe: &mut Frontend) {
        if let Some(ed) = fe.editor.as_mut() {
            ed.filecontents.push_str(&format!(
                "{}\n\n{}\n",
                self.question.extended_description(),
                self.question.description()
            ));
            let default = self.question.value_opt().unwrap_or_default();
            ed.filecontents
                .push_str(&format!("{}=\"{}\"\n\n", self.question.name(), default));
        }
    }

    fn show_editor_boolean(&mut self, fe: &mut Frontend) {
        if let Some(ed) = fe.editor.as_mut() {
            ed.filecontents.push_str(&format!(
                "{}\n\n({}).\n{}\n",
                self.question.extended_description(),
                gettext("Choices").to_string() + ": " + &gettext("yes") + ", " + &gettext("no"),
                self.question.description()
            ));
            let mut default = self.question.value_opt().unwrap_or_default();
            if default == "true" {
                default = gettext("yes");
            } else if default == "false" {
                default = gettext("no");
            }
            ed.filecontents
                .push_str(&format!("{}=\"{}\"\n\n", self.question.name(), default));
        }
    }

    fn show_editor_select(&mut self, fe: &mut Frontend) {
        if let Some(ed) = fe.editor.as_mut() {
            let default = self.translate_default_select();
            let choices = self.question.choices_split();
            ed.filecontents.push_str(&format!(
                "{}\n\n({}).\n{}\n",
                self.question.extended_description(),
                gettext("Choices").to_string() + ": " + &choices.join(", "),
                self.question.description()
            ));
            ed.filecontents
                .push_str(&format!("{}=\"{}\"\n\n", self.question.name(), default));
        }
    }

    fn show_editor_multiselect(&mut self, fe: &mut Frontend) {
        if let Some(ed) = fe.editor.as_mut() {
            let choices = self.question.choices_split();
            let defaults = self.translate_default_multi();
            ed.filecontents.push_str(&format!(
                "{}\n\n({}).\n{}\n{}\n",
                self.question.extended_description(),
                gettext("Choices").to_string() + ": " + &choices.join(", "),
                gettext(
                    "(Enter zero or more items separated by a comma followed by a space (', ').)"
                ),
                self.question.description()
            ));
            ed.filecontents.push_str(&format!(
                "{}=\"{}\"\n\n",
                self.question.name(),
                defaults.join(", ")
            ));
        }
    }

    // ---- Progress element methods ----

    /// `Element::Progress::start` per kind.
    pub fn progress_start(&mut self, fe: &mut Frontend) {
        let kind = fe.kind;
        match kind {
            "Dialog" => {
                fe.title_set(&self.question.description());
                let (text, lines, columns) = if let Some(info) = self.info_q.borrow().clone() {
                    fe.sizetext(&info.description())
                } else {
                    fe.sizetext(" ")
                };
                let mut cols = columns;
                if fe.screenwidth - fe.columnspacer > cols {
                    cols = fe.screenwidth - fe.columnspacer;
                }
                let pct = self.progress_percent();
                let mut params: Vec<String> = vec!["--gauge".to_string()];
                if !fe.dashsep.is_empty() {
                    params.push(fe.dashsep.clone());
                }
                params.push(text);
                params.push((lines + fe.spacer).to_string());
                params.push(cols.to_string());
                params.push(pct.to_string());
                let _ = fe.startdialog(&self.question, true, &params);
                self.lines.set(lines);
                self.columns.set(columns);
            }
            "Teletype" | "Readline" | "Text" => {
                fe.title_set(&self.question.description());
                fe.display("");
                self.last.set(0);
            }
            "Noninteractive" => {}
            _ => {}
        }
    }

    /// restart after showdialog (perl progress_bar->start).
    pub fn progress_start_again(&mut self, fe: &mut Frontend) {
        self.progress_start(fe);
    }

    /// `Element::Progress::set`.
    pub fn progress_set(&mut self, fe: &mut Frontend, value: &str) -> bool {
        *self.pcur.borrow_mut() = value.to_string();
        match fe.kind {
            "Dialog" => {
                let pct = self.progress_percent();
                let data = format!("{}\n", pct);
                fe.dialog_input_write(data.as_bytes());
                true
            }
            "Teletype" | "Readline" | "Text" => {
                let new = self.teletype_percent();
                if new < self.last.get() {
                    self.last.set(0);
                }
                if new / 10 == self.last.get() / 10 {
                    return true;
                }
                self.last.set(new);
                fe.display(&format!("..{}%", new));
                true
            }
            _ => true,
        }
    }

    /// `Element::Progress::info`.
    pub fn progress_info(&mut self, fe: &mut Frontend, question: &Rc<Question>) -> bool {
        match fe.kind {
            "Dialog" => {
                *self.info_q.borrow_mut() = Some(question.clone());
                let (text, lines, columns) = fe.sizetext(&question.description());
                if lines > self.lines.get() || columns > self.columns.get() {
                    self.progress_stop(fe);
                    self.progress_start(fe);
                }
                let pct = self.progress_percent();
                let data = format!("XXX\n{}\n{}\nXXX\n{}\n", pct, text, pct);
                fe.dialog_input_write(data.as_bytes());
                true
            }
            "Teletype" | "Readline" | "Text" => true, // info returns 1
            _ => true,
        }
    }

    /// `Element::Progress::stop`.
    pub fn progress_stop(&mut self, fe: &mut Frontend) {
        match fe.kind {
            "Dialog" => {
                fe.waitdialog_pub(false);
                fe.title_set(&fe.requested_title.clone());
            }
            "Teletype" | "Readline" | "Text" => {
                fe.display("\n");
                let rt = fe.requested_title.clone();
                fe.title_set(&rt);
            }
            _ => {}
        }
    }

    /// Dialog::Progress::_percent — line 23.
    fn progress_percent(&self) -> i64 {
        let (c, mn, mx) = (
            self.pcur.borrow().clone(),
            self.pmin.borrow().clone(),
            self.pmax.borrow().clone(),
        );
        progress_pct(&c, &mn, &mx, "Element/Dialog/Progress.pm", 23)
    }

    /// Teletype::Progress::set inline calc — line 26.
    fn teletype_percent(&self) -> i64 {
        let (c, mn, mx) = (
            self.pcur.borrow().clone(),
            self.pmin.borrow().clone(),
            self.pmax.borrow().clone(),
        );
        progress_pct(&c, &mn, &mx, "Element/Teletype/Progress.pm", 26)
    }

    // ---- Editor::value overrides are applied in command_go via
    // question_field dispatch; element value stays raw here. ----
}

/// `use integer` percent: ((cur - min) * 100 / (max - min)).
/// Operand numification warns right-operand-first (perl stack
/// order); division by zero is a fatal die.
fn progress_pct(cur: &str, min: &str, max: &str, file: &str, line: u32) -> i64 {
    warn_sub(min, cur, file, line); // cur - min: right=min, left=cur
    warn_sub(min, max, file, line); // max - min: right=min (dedup), left=max
    let a = iv(cur) - iv(min);
    let b = iv(max) - iv(min);
    if b == 0 {
        eprintln!(
            "Illegal division by zero at /usr/share/perl5/Debconf/{} line {}{}.",
            file,
            line,
            super::input_loc()
        );
        std::process::exit(255);
    }
    a.wrapping_mul(100).wrapping_div(b)
}

/// warn for `left - right` — right operand numified first.
fn warn_sub(right: &str, left: &str, file: &str, line: u32) {
    let (_, okr) = super::perl_num(right);
    if !okr {
        super::perl_warn_not_numeric(right, "subtract", file, line);
    }
    let (_, okl) = super::perl_num(left);
    if !okl {
        super::perl_warn_not_numeric(left, "subtract", file, line);
    }
}

fn iv(s: &str) -> i64 {
    super::perl_num(s).0 as i64
}

fn parse_range(item: &str) -> Option<(i64, i64)> {
    // /\A(\d+)-(\d+)\Z/
    let (b, e) = item.split_once('-')?;
    if b.is_empty() || e.is_empty() || b.contains('-') || e.contains('-') {
        return None;
    }
    if !b.chars().all(|c| c.is_ascii_digit()) || !e.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((b.parse().ok()?, e.parse().ok()?))
}

/// perl `Text::Wrap::wrap` approximation for the sendmail path —
/// columns=75, break on whitespace, expand tabs.
fn text_wrap(text: &str, columns: usize) -> String {
    encoding::set_columns(columns);
    wrap("", "", text)
}

thread_local! {
    /// `_loadelementclass` — `eval "use Debconf::Element::$type"` runs
    /// once per type (can() guard + $nouse on failure).
    static ELEMENT_EVALED: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

pub fn element_class_exists(kind: &str, cls: &str) -> bool {
    // Whether `Debconf::Element::<kind>::<Cls>` exists in perl.
    // Passthrough uses base Element/Select/Multiselect pseudo-classes.
    let key = format!("{}::{}", kind, ucfirst(cls));
    if ELEMENT_EVALED.with(|e| e.borrow_mut().insert(key)) {
        super::eval_tick();
    }
    let supported: &[&str] = match kind {
        "Noninteractive" => &[
            "boolean",
            "error",
            "multiselect",
            "note",
            "password",
            "progress",
            "select",
            "string",
            "text",
        ],
        "Teletype" => &[
            "boolean",
            "error",
            "multiselect",
            "note",
            "password",
            "progress",
            "select",
            "string",
            "text",
        ],
        "Dialog" => &[
            "boolean",
            "error",
            "multiselect",
            "note",
            "password",
            "progress",
            "select",
            "string",
            "text",
        ],
        "Editor" => &[
            "boolean",
            "error",
            "multiselect",
            "note",
            "password",
            "progress",
            "select",
            "string",
            "text",
        ],
        "Passthrough" => &["select", "multiselect"],
        _ => &[],
    };
    supported.iter().any(|s| s.eq_ignore_ascii_case(cls))
}

/// `Debconf::Element::<kind>::<ucfirst(type)>` class lookup for
/// makeelement — Passthrough maps non-choice types to base Element.
pub fn element_class_name(kind: &str, qtype: &str) -> String {
    if kind == "Passthrough" {
        if qtype == "select" || qtype == "multiselect" {
            return format!("Element::{}", ucfirst(qtype));
        }
        return "Element".to_string();
    }
    format!("Element::{}::{}", kind, ucfirst(qtype))
}
