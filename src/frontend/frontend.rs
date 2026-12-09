//! `Debconf::FrontEnd` and subclasses — Noninteractive, Passthrough,
//! Teletype (via ScreenSize), Dialog, Editor, plus the init-failure
//! paths of Readline/Text/Gnome/Kde/Web.

use super::element::Element;
use super::encoding::{self, width, wrap};
use crate::db::config as dbconf;
use crate::db::question::Question;
use crate::frontend::{debug, gettext};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::rc::Rc;

/// perl `Debconf::Base` AUTOLOAD field bag + FrontEnd methods.
pub struct Frontend {
    /// elementtype — perl class-name tail.
    pub kind: &'static str,
    pub elements: Vec<Rc<RefCell<Element>>>,
    /// `interactive` — perl '' (falsy) or 1.
    pub interactive: bool,
    /// `capb` — None = perl `exists` false; Some = field value.
    pub capb: Option<String>,
    pub title: String,
    pub requested_title: String,
    /// `info` — question object or none.
    pub info_q: Option<Rc<Question>>,
    pub need_tty: bool,
    pub progress_bar: Option<Rc<RefCell<Element>>>,
    // ScreenSize
    pub screenheight: i64,
    pub screenwidth: i64,
    pub screenheight_guessed: bool,
    // Teletype
    pub linecount: i64,
    pub promptdefault: bool,
    // Dialog
    pub program: String,
    pub dashsep: String,
    pub borderwidth: i64,
    pub borderheight: i64,
    pub spacer: i64,
    pub titlespacer: i64,
    pub columnspacer: i64,
    pub selectspacer: i64,
    pub hasoutputfd: bool,
    pub dialog: Option<DialogState>,
    /// AUTOLOAD `backup` flag.
    pub backup: bool,
    /// `{capb_backup}` — perl '' or 1.
    pub capb_backup: bool,
    // Passthrough
    pub pt: Option<Passthrough>,
    // Editor
    pub editor: Option<EditorState>,
    /// Catch-all AUTOLOAD string fields.
    pub extra: HashMap<String, String>,
}

pub struct Passthrough {
    pub read: BufReader<Box<dyn Read>>,
    pub write: Box<dyn Write>,
    pub same_handle: bool,
}

/// `Debconf::FrontEnd::Dialog` child-process state.
pub struct DialogState {
    pub child: Child,
    pub input_wtr: Option<ChildStdin>,
    pub errfh: ChildStderr,
    /// `--output-fd` tempfile path.
    pub output_path: Option<PathBuf>,
    /// args for the `--yesno\s` check in waitdialog.
    pub last_args: Vec<String>,
}

/// `Debconf::FrontEnd::Editor` state.
pub struct EditorState {
    pub filecontents: String,
    pub tmpfile: PathBuf,
}

/// perl wantarray/scalar/undef dialog result.
pub enum DialogRet {
    Value(String),
    Pair(i64, String),
    Backup,
}

impl Frontend {
    /// `Debconf::Base::new` + `FrontEnd::init`.
    pub fn new(kind: &'static str) -> Frontend {
        let mut f = Frontend {
            kind,
            elements: Vec::new(),
            interactive: false,
            capb: None,
            title: String::new(),
            requested_title: String::new(),
            info_q: None,
            need_tty: true,
            progress_bar: None,
            screenheight: 0,
            screenwidth: 0,
            screenheight_guessed: false,
            linecount: 0,
            promptdefault: false,
            program: String::new(),
            dashsep: String::new(),
            borderwidth: 0,
            borderheight: 0,
            spacer: 0,
            titlespacer: 0,
            columnspacer: 0,
            selectspacer: 0,
            hasoutputfd: false,
            dialog: None,
            backup: false,
            capb_backup: false,
            pt: None,
            editor: None,
            extra: HashMap::new(),
        };
        f.base_init();
        f
    }

    fn base_init(&mut self) {
        // FrontEnd::init field defaults (Base::new blesses empty hash;
        // init sets these).
        self.elements = Vec::new();
        self.interactive = false;
        self.capb = None;
        self.title = String::new();
        self.requested_title = String::new();
        self.info_q = None;
        self.need_tty = true;
    }

    fn screensize_init(&mut self) {
        self.resize();
    }

    fn resize(&mut self) {
        if let Ok(v) = std::env::var("LINES") {
            self.screenheight = v.parse().unwrap_or(0);
            self.screenheight_guessed = false;
        } else {
            let out = stty_a();
            if let Some(r) = stty_num(&out, "rows") {
                self.screenheight = r;
                self.screenheight_guessed = false;
            } else {
                self.screenheight = 25;
                self.screenheight_guessed = true;
            }
        }
        if let Ok(v) = std::env::var("COLUMNS") {
            self.screenwidth = v.parse().unwrap_or(0);
        } else {
            let out = stty_a();
            self.screenwidth = stty_num(&out, "columns").unwrap_or(80);
        }
    }

    /// Teletype::init (ScreenSize + interactive + linecount).
    pub fn teletype_init(&mut self) {
        self.screensize_init();
        self.interactive = true;
        self.linecount = 0;
    }

    /// Noninteractive::init.
    pub fn noninteractive_init(&mut self) {
        self.base_init();
        self.need_tty = false;
    }

    /// Passthrough::init — env fds/socket.
    pub fn passthrough_init(&mut self) -> Result<(), String> {
        if self.pt.is_none() {
            self.pt = Some(init_fh_from_env()?);
        }
        self.base_init();
        self.elements = Vec::new();
        self.interactive = true;
        self.need_tty = false;
        Ok(())
    }

    /// Dialog::init — TERM checks + program selection.
    pub fn dialog_init(&mut self) -> Result<(), String> {
        self.screensize_init();
        std::env::remove_var("POSIXLY_CORRECT");
        std::env::remove_var("POSIX_ME_HARDER");

        let term = std::env::var("TERM").unwrap_or_default();
        if term.is_empty() {
            return Err(gettext("TERM is not set, so the dialog frontend is not usable.") + "\n");
        } else if term.to_lowercase().contains("emacs") {
            return Err(gettext("Dialog frontend is incompatible with emacs shell buffers") + "\n");
        } else if term == "dumb" || term == "unknown" {
            return Err(gettext(
                "Dialog frontend will not work on a dumb terminal, an emacs shell buffer, or without a controlling terminal.",
            ) + "\n");
        }

        self.interactive = true;
        self.capb = Some("backup".to_string());

        let find = path_find;
        let version_ok = |prog: &str| -> bool {
            Command::new(prog)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };
        let force_dialog = std::env::var("DEBCONF_FORCE_DIALOG").is_ok();
        let force_xdialog = std::env::var("DEBCONF_FORCE_XDIALOG").is_ok();

        if find("whiptail")
            && (!force_dialog || !find("dialog"))
            && (!force_xdialog || !find("Xdialog"))
            && version_ok("whiptail")
        {
            self.program = "whiptail".to_string();
            self.dashsep = "--".to_string();
            self.borderwidth = 5;
            self.borderheight = 6;
            self.spacer = 1;
            self.titlespacer = 10;
            self.columnspacer = 3;
            self.selectspacer = 13;
            self.hasoutputfd = true;
        } else if find("dialog") && (!force_xdialog || !find("Xdialog")) && version_ok("dialog") {
            self.program = "dialog".to_string();
            self.dashsep = String::new();
            self.borderwidth = 7;
            self.borderheight = 6;
            self.spacer = 0;
            self.titlespacer = 4;
            self.columnspacer = 2;
            self.selectspacer = 0;
            self.hasoutputfd = true;
        } else if find("Xdialog") && std::env::var("DISPLAY").is_ok() {
            self.program = "Xdialog".to_string();
            self.borderwidth = 7;
            self.borderheight = 20;
            self.spacer = 0;
            self.titlespacer = 10;
            self.selectspacer = 0;
            self.columnspacer = 2;
            self.screenheight = 200;
            self.hasoutputfd = false;
        } else {
            return Err(format!(
                "{} at /usr/share/perl5/Debconf/FrontEnd/Dialog.pm line 79.",
                gettext(
                    "No usable dialog-like program is installed, so the dialog based frontend cannot be used."
                )
            ));
        }

        if self.screenheight < 13 || self.screenwidth < 31 {
            return Err(gettext(
                "Dialog frontend requires a screen at least 13 lines tall and 31 columns wide.",
            ) + "\n");
        }
        Ok(())
    }

    /// Editor::init — ScreenSize + interactive.
    pub fn editor_init(&mut self) {
        self.screensize_init();
        self.interactive = true;
    }

    /// Readline::init — tty check; on success behaves as Teletype
    /// (elementtype 'Teletype' in perl too).
    pub fn readline_init(&mut self) -> Result<(), String> {
        self.teletype_init();
        if !stdin_is_tty() {
            return Err(gettext("This frontend requires a controlling tty.") + "\n");
        }
        Ok(())
    }

    /// Gnome::init headless path.
    pub fn gnome_init(&mut self) -> Result<(), String> {
        self.base_init();
        if std::env::var("DISPLAY")
            .map(|d| d.is_empty())
            .unwrap_or(true)
        {
            return Err("DISPLAY problem?\n".to_string());
        }
        self.interactive = true;
        self.capb = Some("backup".to_string());
        self.need_tty = false;
        Ok(())
    }

    /// Kde::init headless path — helper exec fails.
    pub fn kde_init(&mut self) -> Result<(), String> {
        eprint!("Unable to execute debconf-kde-helper - is debconf-kde-helper installed?");
        Err("debconf-kde-helper terminated abnormally (exit status: 10)\n".to_string())
    }

    /// Web::init — binds 127.0.0.1:8001 (perl default port).
    pub fn web_init(&mut self) -> Result<(), String> {
        self.base_init();
        self.interactive = true;
        self.capb = Some("backup".to_string());
        self.need_tty = false;
        let port: u16 = 8001;
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => {
                self.extra.insert("web_port".to_string(), port.to_string());
                std::mem::forget(l);
                eprintln!(
                    "{}",
                    gettext(&format!(
                        "Note: Debconf is running in web mode. Go to http://localhost:{}/",
                        port
                    ))
                );
                Ok(())
            }
            Err(e) => Err(format!(
                "Can't bind to {}: {} at /usr/share/perl5/Debconf/FrontEnd/Web.pm line 33.",
                port,
                errno_str(&e)
            )),
        }
    }

    // ---- element management ----

    /// `FrontEnd::makeelement`.
    pub fn makeelement(
        &self,
        question: &Rc<Question>,
        nodebug: bool,
    ) -> Option<Rc<RefCell<Element>>> {
        if self.kind == "Passthrough" {
            // Passthrough::makeelement — no class loading.
            return Some(Element::new(question.clone(), "Passthrough"));
        }
        let qtype = question_type(question);
        let cls = format!("Element::{}::{}", self.kind, ucfirst(&qtype));
        let short = qtype.clone();
        if !super::element::element_class_exists(self.kind, &short) {
            if !nodebug {
                crate::db::driver::warn(&[format!(
                    "Unable to load Debconf::{}. Failed because: {}",
                    cls,
                    super::eval_err_text(&cls)
                )]);
            }
            return None;
        }
        Some(Element::new(question.clone(), self.kind))
    }

    /// `FrontEnd::add`.
    pub fn add(&mut self, element: Rc<RefCell<Element>>) {
        let q = element.borrow().question.clone();
        for e in &self.elements {
            if Rc::ptr_eq(&e.borrow().question, &q) {
                return;
            }
        }
        self.elements.push(element);
    }

    /// `FrontEnd::go` — dispatches per kind.
    pub fn go(&mut self) -> bool {
        self.backup = false;
        match self.kind {
            "Passthrough" => return self.pt_go(),
            "Editor" => return self.editor_go(),
            _ => {}
        }
        let elements: Vec<Rc<RefCell<Element>>> = self.elements.clone();
        for element in elements {
            element.borrow_mut().show(self);
            if self.backup && self.capb_backup {
                return false;
            }
        }
        true
    }

    /// `FrontEnd::progress_start` — Passthrough overrides.
    pub fn progress_start(&mut self, min: &str, max: &str, question: &Rc<Question>) {
        if self.kind == "Passthrough" {
            self.pt_progress_start(min, max, question);
            return;
        }
        let qtype = "progress";
        if !super::element::element_class_exists(self.kind, qtype) {
            return;
        }
        let element = Element::new_progress(question.clone(), self.kind);
        *element.borrow().pmin.borrow_mut() = min.to_string();
        *element.borrow().pmax.borrow_mut() = max.to_string();
        *element.borrow().pcur.borrow_mut() = min.to_string();
        element.borrow_mut().progress_start(self);
        self.progress_bar = Some(element);
    }

    /// `Can't call method on undefined` for missing progress_bar.
    fn cant_call_progress(&self, method: &str, line: u32) -> ! {
        eprintln!(
            "Can't call method \"{}\" on an undefined value at /usr/share/perl5/Debconf/FrontEnd.pm line {}.",
            method, line
        );
        std::process::exit(255);
    }

    pub fn progress_set(&mut self, value: &str) -> bool {
        match self.kind {
            "Passthrough" => self.pt_progress_set(value),
            _ => {
                let pb = self.progress_bar.clone();
                match pb {
                    Some(pb) => pb.borrow_mut().progress_set(self, value),
                    None => self.cant_call_progress("set", 127),
                }
            }
        }
    }

    pub fn progress_step(&mut self, inc: &str) -> bool {
        match self.kind {
            "Passthrough" => self.pt_progress_step(inc),
            _ => {
                let pb = self.progress_bar.clone();
                let cur = match &pb {
                    Some(pb) => pb.borrow().pcur.borrow().clone(),
                    None => self.cant_call_progress("progress_cur", 135),
                };
                // FrontEnd.pm:135 — `progress_cur + $inc`, plain `+`
                // (no `use integer`): warns right operand first.
                let (_, oki) = super::perl_num(inc);
                if !oki {
                    super::perl_warn_not_numeric(inc, "addition", "FrontEnd.pm", 135);
                }
                let (_, okc) = super::perl_num(&cur);
                if !okc {
                    super::perl_warn_not_numeric(&cur, "addition", "FrontEnd.pm", 135);
                }
                let sum = super::perl_num(inc).0 + super::perl_num(&cur).0;
                let s = if sum == sum.trunc() && sum.abs() < 1e15 {
                    format!("{}", sum as i64)
                } else {
                    format!("{}", sum)
                };
                match &pb {
                    Some(pb) => pb.borrow_mut().progress_set(self, &s),
                    None => unreachable!(),
                }
            }
        }
    }

    pub fn progress_info(&mut self, question: &Rc<Question>) -> bool {
        match self.kind {
            "Passthrough" => self.pt_progress_info(question),
            _ => {
                let pb = self.progress_bar.clone();
                match pb {
                    Some(pb) => pb.borrow_mut().progress_info(self, question),
                    None => self.cant_call_progress("info", 143),
                }
            }
        }
    }

    pub fn progress_stop(&mut self) {
        match self.kind {
            "Passthrough" => self.pt_progress_stop(),
            _ => {
                let pb = match self.progress_bar.take() {
                    Some(pb) => pb,
                    None => self.cant_call_progress("stop", 150),
                };
                pb.borrow_mut().progress_stop(self);
            }
        }
    }

    /// progress_stop used by ConfModule 'stop' — same as progress_stop.
    pub fn progress_stop_pub(&mut self) {
        self.progress_stop();
    }

    /// `FrontEnd::clear`.
    pub fn clear(&mut self) {
        self.elements = Vec::new();
    }

    /// `FrontEnd::default_title`.
    pub fn default_title(&mut self, owner: &str) {
        self.title = gettext(&format!("Configuring {}", owner));
        self.requested_title = self.title.clone();
    }

    /// `FrontEnd::shutdown` — Passthrough closes fds.
    pub fn shutdown(&mut self) {
        if self.kind == "Passthrough" {
            self.pt = None;
        }
    }

    // ---- AUTOLOAD field accessors used by ConfModule ----

    /// `title` setter — Passthrough talks TITLE.
    pub fn title_set(&mut self, title: &str) {
        if self.kind == "Passthrough" {
            self.pt_title(title);
        } else {
            self.title = title.to_string();
        }
    }

    /// `capb` getter — Passthrough queries remote.
    pub fn capb_get(&mut self) -> String {
        if self.kind == "Passthrough" {
            return self.pt_capb();
        }
        self.capb.clone().unwrap_or_default()
    }

    /// `capb_backup` setter — Passthrough talks CAPB backup.
    pub fn capb_backup_set(&mut self, val: bool) {
        self.capb_backup = val;
        if self.kind == "Passthrough" && val {
            let _ = self.talk(&["CAPB".to_string(), "backup".to_string()]);
        }
    }

    /// `settitle` — only Passthrough defines it (`can('settitle')`).
    pub fn can_settitle(&self) -> bool {
        self.kind == "Passthrough"
    }
    pub fn settitle_q(&mut self, question: &Rc<Question>) {
        if self.kind == "Passthrough" {
            self.pt_settitle(question);
        } else {
            self.title_set(&question.description());
        }
    }

    /// AUTOLOAD misc string fields (`visible`, `backed_up`, ...).
    pub fn extra_field(&self, name: &str) -> String {
        self.extra.get(name).cloned().unwrap_or_default()
    }
    pub fn set_extra_field(&mut self, name: &str, value: &str) {
        self.extra.insert(name.to_string(), value.to_string());
    }

    /// `$frontend->visible($q,$p)` — FrontEnd has NO visible method;
    /// AUTOLOAD makes this a field setter returning the question
    /// (truthy) — command_visible always answers "true". Faithful.
    pub fn visible_quirk(&mut self, question: &Rc<Question>) {
        self.extra
            .insert("visible".to_string(), question.name().to_string());
    }

    // ---- display / prompt ----

    pub fn display(&mut self, text: &str) {
        match self.kind {
            "Noninteractive" => {
                encoding::set_columns(76);
                let wrapped = wrap("", "", text);
                self.display_nowrap(&wrapped);
            }
            "Teletype" => {
                encoding::set_columns(self.screenwidth.max(0) as usize);
                let wrapped = wrap("", "", text);
                self.display_nowrap(&wrapped);
            }
            _ => {}
        }
    }

    pub fn display_nowrap(&mut self, text: &str) {
        match self.kind {
            "Noninteractive" => {
                // perl split(/\n/) drops trailing empty fields.
                let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
                while lines.last().map(|l| l.is_empty()) == Some(true) {
                    lines.pop();
                }
                if text.ends_with('\n') {
                    lines.push(String::new());
                }
                if !self.title.is_empty() {
                    let t = std::mem::take(&mut self.title);
                    lines.insert(0, String::new());
                    lines.insert(0, "-".repeat(width(&t).max(0) as usize));
                    lines.insert(0, t);
                }
                for l in lines {
                    println!("{}", l);
                }
            }
            "Teletype" => {
                if dbconf::terse() == "true" {
                    return;
                }
                // perl split(/\n/) drops trailing empty fields.
                let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
                while lines.last().map(|l| l.is_empty()) == Some(true) {
                    lines.pop();
                }
                if text.ends_with('\n') {
                    lines.push(String::new());
                }
                if !self.title.is_empty() {
                    let t = std::mem::take(&mut self.title);
                    lines.insert(0, String::new());
                    lines.insert(0, "-".repeat(width(&t).max(0) as usize));
                    lines.insert(0, t);
                }
                for l in lines {
                    if !self.screenheight_guessed && self.screenheight > 2 {
                        self.linecount += 1;
                        if self.linecount > self.screenheight - 2 {
                            let resp = self.prompt("[More]", "", &[]);
                            if resp.as_deref() == Some("q") {
                                break;
                            }
                        }
                    }
                    println!("{}", l);
                }
            }
            _ => {}
        }
    }

    /// Teletype::prompt — default/completions ignored like perl.
    pub fn prompt(
        &mut self,
        prompt_text: &str,
        _default: &str,
        _completions: &[String],
    ) -> Option<String> {
        if self.kind != "Teletype" {
            return None;
        }
        self.linecount = 0;
        print!("{} ", prompt_text);
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        // perl prompt: display_nowrap("\n") runs even on EOF.
        let n = std::io::stdin().read_line(&mut line).ok()?;
        if line.ends_with('\n') {
            line.pop();
        }
        self.display_nowrap("\n");
        if n == 0 {
            return None;
        }
        Some(line)
    }

    /// Teletype::prompt_password — stty -echo/sane.
    pub fn prompt_password(
        &mut self,
        prompt_text: &str,
        default: &str,
        _question: Option<&Rc<Question>>,
    ) -> Option<String> {
        if self.kind != "Teletype" {
            return self.prompt(prompt_text, default, &[]);
        }
        let _ = Command::new("stty")
            .arg("-echo")
            .stderr(Stdio::null())
            .status();
        let ret = self.prompt(prompt_text, default, &[]);
        let _ = Command::new("stty")
            .arg("sane")
            .stderr(Stdio::null())
            .status();
        ret
    }

    // ---- Dialog helpers ----

    pub fn sizetext(&mut self, text: &str) -> (String, i64, i64) {
        encoding::set_columns(
            (self.screenwidth - self.borderwidth - self.columnspacer).max(0) as usize,
        );
        let text = wrap("", "", text);
        let lines: Vec<&str> = text.split('\n').collect();
        let mut window_columns = width(&self.title) + self.titlespacer;
        for l in &lines {
            let w = width(l);
            if w > window_columns {
                window_columns = w;
            }
        }
        let nlines = lines.len() as i64 + self.borderheight;
        let w = window_columns + self.borderwidth;
        (text, nlines, w)
    }

    pub fn ellipsize(&mut self, text: &str) -> String {
        if self.program != "whiptail" {
            return text.to_string();
        }
        encoding::set_columns(
            (self.screenwidth - self.borderwidth - self.columnspacer - self.selectspacer).max(0)
                as usize,
        );
        let mut t = text.to_string();
        if width(&t) > encoding::columns() as i64 {
            encoding::set_columns(encoding::columns().saturating_sub(3));
            let first = wrap("", "", &t)
                .split('\n')
                .next()
                .unwrap_or("")
                .to_string();
            t = format!("{}...", first);
        }
        t
    }

    pub fn hide_escape(line: &str) -> String {
        line.replace("\\n", "\\\u{2060}n")
    }

    pub fn showtext(&mut self, question: &Rc<Question>, intext: &str) {
        let lines_total = self.screenheight;
        let (text, _height, w) = self.sizetext(intext);
        let lines: Vec<&str> = text.split('\n').collect();
        let mut args: Vec<String> = vec!["--msgbox".to_string(), lines.join("\n")];
        let num;
        if lines_total - 4 - self.borderheight < lines.len() as i64 {
            num = lines_total - 4 - self.borderheight;
            if self.program == "whiptail" {
                args.push("--scrolltext".to_string());
            } else {
                let path = tmpfile_path("debconf-text");
                let joined = lines
                    .iter()
                    .map(|l| Self::hide_escape(l))
                    .collect::<Vec<_>>()
                    .join("\n");
                let _ = std::fs::write(&path, joined);
                args = vec!["--textbox".to_string(), path.display().to_string()];
            }
        } else {
            num = lines.len() as i64;
        }
        args.push((num + self.borderheight).to_string());
        args.push(w.to_string());
        let is_textbox = args[0] == "--textbox";
        self.showdialog(question, &args);
        if is_textbox {
            if let Some(p) = args.get(1) {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    pub fn makeprompt(
        &mut self,
        question: &Rc<Question>,
        freelines_extra: i64,
    ) -> (String, i64, i64) {
        let freelines = self.screenheight - self.borderheight + 1 + freelines_extra;
        let (mut text, mut lines, mut columns) = self.sizetext(&format!(
            "{}\n\n{}",
            question.extended_description(),
            question.description()
        ));
        if lines > freelines {
            self.showtext(question, &question.extended_description());
            let r = self.sizetext(&question.description());
            text = r.0;
            lines = r.1;
            columns = r.2;
        }
        (text, lines, columns)
    }

    /// `FrontEnd::startdialog`.
    pub fn startdialog(
        &mut self,
        _question: &Rc<Question>,
        wantinputfd: bool,
        params: &[String],
    ) -> Result<(), String> {
        debug(
            "debug",
            &[format!(
                "preparing to run dialog. Params are: {},{}",
                self.program,
                params.join(",")
            )],
        );
        let mut args: Vec<String> = params.to_vec();
        if !self.capb_backup && !args.iter().any(|a| a == "--defaultno") {
            if self.program != "Xdialog" {
                args.insert(0, "--nocancel".to_string());
            } else {
                args.insert(0, "--no-cancel".to_string());
            }
        }
        if self.program == "Xdialog" && args.first().map(|s| s.as_str()) == Some("--passwordbox") {
            args[0] = "--password --inputbox".to_string();
        }

        let backtitle = match &self.info_q {
            Some(q) => q.description(),
            None => gettext("Package configuration"),
        };

        let mut output_path = None;
        if self.hasoutputfd {
            let p = tmpfile_path("debconf-output");
            output_path = Some(p.clone());
            args.insert(0, "3".to_string());
            args.insert(0, "--output-fd".to_string());
        }

        let mut full: Vec<String> = vec![
            "--backtitle".to_string(),
            backtitle,
            "--title".to_string(),
            self.title.clone(),
        ];
        full.extend(args);

        let mut cmd = if self.hasoutputfd {
            let mut c = Command::new("sh");
            c.arg("-c")
                .arg("exec \"$0\" \"$@\" 3>\"$SIGMAOS_DEBCONF_OF\"")
                .arg(&self.program)
                .args(&full)
                .env(
                    "SIGMAOS_DEBCONF_OF",
                    output_path.as_ref().unwrap().display().to_string(),
                );
            c
        } else {
            let mut c = Command::new(&self.program);
            c.args(&full);
            c
        };
        if wantinputfd {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::inherit());
        }
        cmd.stdout(Stdio::inherit()).stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{}: {}", self.program, errno_str(&e)))?;
        let input_wtr = if wantinputfd {
            child.stdin.take()
        } else {
            None
        };
        let errfh = child.stderr.take().unwrap();
        self.dialog = Some(DialogState {
            child,
            input_wtr,
            errfh,
            output_path,
            last_args: params.to_vec(),
        });
        Ok(())
    }

    /// `FrontEnd::waitdialog` — wantarray flag selects Pair vs Value.
    pub fn waitdialog(&mut self, wantarray: bool) -> DialogRet {
        let mut d = self.dialog.take().expect("waitdialog without startdialog");
        if let Some(w) = d.input_wtr.take() {
            drop(w);
        }
        let code = d
            .child
            .wait()
            .map(|s| s.code().unwrap_or(0) as i64)
            .unwrap_or(0);

        let mut output = String::new();
        if self.hasoutputfd {
            if let Some(p) = &d.output_path {
                if let Ok(data) = std::fs::read(p) {
                    output = String::from_utf8_lossy(&data).into_owned();
                }
                let _ = std::fs::remove_file(p);
            }
            let mut error = 0i64;
            let mut line = String::new();
            let mut rdr = BufReader::new(&mut d.errfh);
            while rdr.read_line(&mut line).unwrap_or(0) > 0 {
                eprint!("{}", line);
                error += 1;
                line.clear();
            }
            if error > 0 {
                // perl die "...\n" → exit 255 ($! is 0 here).
                eprintln!(
                    "debconf: {} output the above errors, giving up!",
                    self.program
                );
                std::process::exit(255);
            }
        } else {
            let mut line = String::new();
            let mut rdr = BufReader::new(&mut d.errfh);
            while rdr.read_line(&mut line).unwrap_or(0) > 0 {
                output.push_str(&line);
                line.clear();
            }
        }
        if output.ends_with('\n') {
            output.pop();
        }
        if output.ends_with('\r') {
            output.pop();
        }

        let joined = d.last_args.join(" ");
        if code == 255 || (code == 1 && !perl_regex_yesno(&joined)) {
            self.backup = true;
            return DialogRet::Backup;
        }
        if wantarray {
            DialogRet::Pair(code, output)
        } else {
            DialogRet::Value(output)
        }
    }

    /// waitdialog for Progress::stop — ignores result.
    pub fn waitdialog_pub(&mut self, wantarray: bool) -> DialogRet {
        if self.dialog.is_some() {
            self.waitdialog(wantarray)
        } else {
            DialogRet::Backup
        }
    }

    /// write to the progress dialog's input pipe.
    pub fn dialog_input_write(&mut self, data: &[u8]) {
        if let Some(d) = self.dialog.as_mut() {
            if let Some(w) = d.input_wtr.as_mut() {
                let _ = w.write_all(data);
                let _ = w.flush();
            }
        }
    }

    /// `FrontEnd::showdialog` — scalar result.
    pub fn showdialog(&mut self, question: &Rc<Question>, params: &[String]) -> DialogRet {
        let esc: Vec<String> = params.iter().map(|p| Self::hide_escape(p)).collect();
        if let Some(pb) = self.progress_bar.clone() {
            pb.borrow_mut().progress_stop(self);
        }
        let ret = match self.startdialog(question, false, &esc) {
            Ok(()) => self.waitdialog(false),
            Err(e) => {
                eprint!("{}", e);
                DialogRet::Backup
            }
        };
        if let Some(pb) = self.progress_bar.clone() {
            pb.borrow_mut().progress_start_again(self);
        }
        ret
    }

    /// `FrontEnd::showdialog` — wantarray result (Boolean).
    pub fn showdialog_pair(&mut self, question: &Rc<Question>, params: &[String]) -> DialogRet {
        let esc: Vec<String> = params.iter().map(|p| Self::hide_escape(p)).collect();
        if let Some(pb) = self.progress_bar.clone() {
            pb.borrow_mut().progress_stop(self);
        }
        let ret = match self.startdialog(question, false, &esc) {
            Ok(()) => self.waitdialog(true),
            Err(e) => {
                eprint!("{}", e);
                DialogRet::Backup
            }
        };
        if let Some(pb) = self.progress_bar.clone() {
            pb.borrow_mut().progress_start_again(self);
        }
        ret
    }

    // ---- Passthrough talk ----

    pub fn talk(&mut self, args: &[String]) -> Option<(String, String)> {
        let pt = self.pt.as_mut()?;
        let command = args
            .iter()
            .map(|a| encoding::to_unicode(a))
            .collect::<Vec<_>>()
            .join(" ");
        debug("developer", &[format!("----> (passthrough) {}", command)]);
        if pt
            .write
            .write_all(format!("{}\n", command).as_bytes())
            .is_err()
        {
            return None;
        }
        let _ = pt.write.flush();
        let mut line = String::new();
        match pt.read.read_line(&mut line) {
            Ok(0) | Err(_) => return None,
            _ => {}
        }
        if line.ends_with('\n') {
            line.pop();
        }
        debug("developer", &[format!("<---- (passthrough) {}", line)]);
        // perl split(' ', $reply, 2): skip leading ws, first ws-run
        // separates tag from the remainder (inner spaces kept).
        let t = line.trim_start_matches(|c: char| c.is_whitespace());
        let (tag, rest) = match t.find(|c: char| c.is_whitespace()) {
            Some(i) => (
                &t[..i],
                t[i..].trim_start_matches(|c: char| c.is_whitespace()),
            ),
            None => (t, ""),
        };
        let val = encoding::convert("UTF-8", rest);
        Some((tag.to_string(), val))
    }

    fn pt_capb(&mut self) -> String {
        if self.capb.is_some() {
            return self.capb.clone().unwrap_or_default();
        }
        match self.talk(&["CAPB".to_string()]) {
            Some((ret, val)) => {
                self.capb = Some(val.clone());
                if ret == "0" {
                    val
                } else {
                    String::new()
                }
            }
            None => {
                self.capb = Some(String::new());
                String::new()
            }
        }
    }

    fn pt_title(&mut self, title: &str) {
        self.title = title.to_string();
        let _ = self.talk(&["TITLE".to_string(), title.to_string()]);
    }

    fn pt_settitle(&mut self, question: &Rc<Question>) {
        self.title = question.description();
        let (tag, typ) = pt_tag_type(question);
        let desc = question.description();
        let extdesc = question.extended_description();
        let _ = self.talk(&["DATA".to_string(), tag.clone(), "type".to_string(), typ]);
        if !desc.is_empty() {
            let _ = self.talk(&[
                "DATA".to_string(),
                tag.clone(),
                "description".to_string(),
                desc.replace('\n', "\\n"),
            ]);
        }
        if !extdesc.is_empty() {
            let _ = self.talk(&[
                "DATA".to_string(),
                tag.clone(),
                "extended_description".to_string(),
                extdesc.replace('\n', "\\n"),
            ]);
        }
        let _ = self.talk(&["SETTITLE".to_string(), tag]);
    }

    /// Passthrough::go — DATA/SET/SUBST/INPUT/GO/GET protocol.
    fn pt_go(&mut self) -> bool {
        let visible: Vec<Rc<RefCell<Element>>> = self
            .elements
            .iter()
            .filter(|e| e.borrow().visible())
            .cloned()
            .collect();
        for element in &visible {
            let q = element.borrow().question.clone();
            let (tag, typ) = pt_tag_type(&q);
            let desc = q.description();
            let extdesc = q.extended_description();
            let default = if typ == "select" {
                element.borrow().translate_default_select()
            } else if typ == "multiselect" {
                element.borrow().translate_default_multi().join(", ")
            } else {
                q.value()
            };
            let _ = self.talk(&[
                "DATA".to_string(),
                tag.clone(),
                "type".to_string(),
                typ.clone(),
            ]);
            if !desc.is_empty() {
                let _ = self.talk(&[
                    "DATA".to_string(),
                    tag.clone(),
                    "description".to_string(),
                    desc.replace('\n', "\\n"),
                ]);
            }
            if !extdesc.is_empty() {
                let _ = self.talk(&[
                    "DATA".to_string(),
                    tag.clone(),
                    "extended_description".to_string(),
                    extdesc.replace('\n', "\\n"),
                ]);
            }
            if typ == "select" || typ == "multiselect" {
                let choices = q.choices();
                let choices = if choices.is_empty() {
                    choices
                } else {
                    choices.replace('\n', "\\n")
                };
                let _ = self.talk(&[
                    "DATA".to_string(),
                    tag.clone(),
                    "choices".to_string(),
                    choices,
                ]);
            }
            if !default.is_empty() {
                let _ = self.talk(&["SET".to_string(), tag.clone(), default]);
            }
            if let Some(db) = crate::db::config_db() {
                for var in db.variables(q.name()) {
                    let val = db.getvariable(q.name(), &var).unwrap_or_default();
                    let _ = self.talk(&["SUBST".to_string(), tag.clone(), var, val]);
                }
            }
            let prio = q.priority_obj().unwrap_or_default();
            let _ = self.talk(&["INPUT".to_string(), prio, tag]);
        }
        if !visible.is_empty() {
            if let Some((tag, _)) = self.talk(&["GO".to_string()]) {
                if tag == "30" && self.capb_backup {
                    return false;
                }
            }
        }
        for element in self.elements.clone() {
            if element.borrow().visible() {
                let q = element.borrow().question.clone();
                let (tag, typ) = pt_tag_type(&q);
                if let Some((ret, val)) = self.talk(&["GET".to_string(), tag.clone()]) {
                    if ret == "0" {
                        debug("developer", &[format!("Got \"{}\" for {}", val, tag)]);
                        let el = element.borrow_mut();
                        if typ == "select" {
                            let v = el.translate_to_c(&val);
                            el.set_value(&v);
                        } else if typ == "multiselect" {
                            let parts: Vec<String> =
                                val.split(", ").map(|p| el.translate_to_c(p)).collect();
                            el.set_value(&parts.join(", "));
                        } else {
                            el.set_value(&val);
                        }
                    }
                }
            } else {
                element.borrow_mut().show(self);
            }
        }
        true
    }

    fn pt_progress_data(&mut self, question: &Rc<Question>) {
        let (tag, typ) = pt_tag_type(question);
        let desc = question.description();
        let extdesc = question.extended_description();
        let _ = self.talk(&["DATA".to_string(), tag.clone(), "type".to_string(), typ]);
        if !desc.is_empty() {
            let _ = self.talk(&[
                "DATA".to_string(),
                tag.clone(),
                "description".to_string(),
                desc.replace('\n', "\\n"),
            ]);
        }
        if !extdesc.is_empty() {
            let _ = self.talk(&[
                "DATA".to_string(),
                tag.clone(),
                "extended_description".to_string(),
                extdesc.replace('\n', "\\n"),
            ]);
        }
    }

    fn pt_progress_start(&mut self, min: &str, max: &str, question: &Rc<Question>) {
        self.pt_progress_data(question);
        let (tag, _) = pt_tag_type(question);
        let _ = self.talk(&[
            "PROGRESS".to_string(),
            "START".to_string(),
            min.to_string(),
            max.to_string(),
            tag,
        ]);
    }

    /// scalar(talk) ne "30" — tag compare; EOF → undef ne "30" →
    /// true with an uninitialized warning.
    fn pt_scalar_ne30(&mut self, args: &[String], line: u32) -> bool {
        match self.talk(args) {
            Some((tag, _)) => tag != "30",
            None => {
                eprintln!(
                    "Use of uninitialized value in string ne at /usr/share/perl5/Debconf/FrontEnd/Passthrough.pm line {}.",
                    line
                );
                true
            }
        }
    }

    fn pt_progress_set(&mut self, value: &str) -> bool {
        self.pt_scalar_ne30(
            &["PROGRESS".to_string(), "SET".to_string(), value.to_string()],
            289,
        )
    }

    fn pt_progress_step(&mut self, inc: &str) -> bool {
        self.pt_scalar_ne30(
            &["PROGRESS".to_string(), "STEP".to_string(), inc.to_string()],
            295,
        )
    }

    fn pt_progress_info(&mut self, question: &Rc<Question>) -> bool {
        self.pt_progress_data(question);
        let (tag, _) = pt_tag_type(question);
        self.pt_scalar_ne30(&["PROGRESS".to_string(), "INFO".to_string(), tag], 301)
    }

    fn pt_progress_stop(&mut self) {
        let _ = self.talk(&["PROGRESS".to_string(), "STOP".to_string()]);
    }

    /// Editor::go — write tempfile, run editor, parse name="value".
    fn editor_go(&mut self) -> bool {
        if self.elements.is_empty() {
            return true;
        }
        let tmp = tmpfile_path("debconf-editor");
        {
            let _ = std::fs::File::create(&tmp);
        }
        self.editor = Some(EditorState {
            filecontents: String::new(),
            tmpfile: tmp.clone(),
        });
        if let Some(ed) = self.editor.as_mut() {
            ed.filecontents.push_str(&wrap_editor_comment(
                &gettext(
                    "You are using the editor-based debconf frontend to configure your system. See the end of this document for detailed instructions.",
                ),
                self.screenwidth,
            ));
            ed.filecontents.push('\n');
            ed.filecontents
                .push_str(&"#".repeat((self.screenwidth - 1).max(0) as usize));
            ed.filecontents.push_str("\n\n");
        }
        let elements: Vec<Rc<RefCell<Element>>> = self.elements.clone();
        for element in &elements {
            element.borrow_mut().show(self);
            if self.backup && self.capb_backup {
                return false;
            }
        }
        let mut contents = String::new();
        if let Some(ed) = self.editor.take() {
            if ed.filecontents.is_empty() {
                let _ = std::fs::remove_file(&tmp);
                return true;
            }
            contents = ed.filecontents;
        }
        contents.push_str(&gettext(
            "The editor-based debconf frontend presents you with one or more text files to edit. This is one such text file. If you are familiar with standard unix configuration files, this file will look familiar to you -- it contains comments interspersed with configuration items. Edit the file, changing any items as necessary, and then save it and exit. At that point, debconf will read the edited file, and use the values you entered to configure the system.",
        ));
        contents.push('\n');
        let _ = std::fs::write(&tmp, &contents);

        let editor = std::env::var("EDITOR")
            .ok()
            .filter(|e| !e.is_empty())
            .or_else(|| std::env::var("VISUAL").ok().filter(|e| !e.is_empty()))
            .unwrap_or_else(|| "/usr/bin/editor".to_string());
        let _ = Command::new("sh")
            .arg("-c")
            .arg(format!("{} \"$1\"", editor))
            .arg("sh")
            .arg(&tmp)
            .status();

        // parse name="value" lines
        let mut by_name: HashMap<String, Rc<RefCell<Element>>> = HashMap::new();
        for e in &self.elements {
            by_name.insert(e.borrow().question.name().to_string(), e.clone());
        }
        if let Ok(data) = std::fs::read_to_string(&tmp) {
            for line in data.lines() {
                if line.trim_start().starts_with('#') {
                    continue;
                }
                if let Some((name, rest)) = line.split_once("=\"") {
                    if let Some(end) = rest.rfind('"') {
                        let val = &rest[..end];
                        if let Some(el) = by_name.get(name.trim()) {
                            apply_editor_value(el, self, val);
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        true
    }
}

/// Editor value() overrides applied after file parse.
fn apply_editor_value(el: &Rc<RefCell<Element>>, fe: &mut Frontend, value: &str) {
    let _ = fe;
    let qtype = super::frontend::question_type(&el.borrow().question);
    match qtype.as_str() {
        "boolean" => {
            let yes = gettext("yes");
            let no = gettext("no");
            if value == "yes" || value == yes {
                el.borrow_mut().set_value("true");
            } else if value == "no" || value == no {
                el.borrow_mut().set_value("false");
            } else {
                let cur = el.borrow().question.value();
                el.borrow_mut().set_value(&cur);
            }
        }
        "select" => {
            let valid: Vec<String> = el.borrow().question.choices_split();
            if valid.iter().any(|c| c == value) {
                let c = el.borrow().translate_to_c(value);
                el.borrow_mut().set_value(&c);
            } else {
                let cur = el.borrow().question.value();
                el.borrow_mut().set_value(&cur);
            }
        }
        "multiselect" => {
            let valid: std::collections::HashSet<String> =
                el.borrow().question.choices_split().into_iter().collect();
            let vals: Vec<String> = value
                .split(", ")
                .filter(|v| valid.contains(*v))
                .map(|v| el.borrow().translate_to_c(v))
                .collect();
            let ordered = el.borrow().order_values(&vals);
            el.borrow_mut().set_value(&ordered.join(", "));
        }
        _ => {
            el.borrow_mut().set_value(value);
        }
    }
}

/// Editor `comment` — wrap('# ','# ',text) to filecontents.
fn wrap_editor_comment(text: &str, screenwidth: i64) -> String {
    encoding::set_columns(screenwidth.max(0) as usize);
    let wrapped = wrap("# ", "# ", text);
    format!("{}\n", wrapped)
}

// ---- helpers ----

/// `Debconf::Path::find` — executable on PATH.
pub fn path_find(name: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(':') {
        if dir.is_empty() {
            continue;
        }
        let p = PathBuf::from(dir).join(name);
        if p.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(md) = std::fs::metadata(&p) {
                    if md.permissions().mode() & 0o111 != 0 {
                        return true;
                    }
                }
            }
            #[cfg(not(unix))]
            return true;
        }
    }
    false
}

fn tmpfile_path(prefix: &str) -> PathBuf {
    let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_string());
    let mut n = 0u32;
    loop {
        let name = if n == 0 {
            format!("{}-{}", prefix, std::process::id())
        } else {
            format!("{}-{}-{}", prefix, std::process::id(), n)
        };
        let candidate = PathBuf::from(&dir).join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return candidate,
            Err(_) => n += 1,
        }
    }
}

fn stty_a() -> String {
    Command::new("stty")
        .arg("-a")
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn stty_num(out: &str, key: &str) -> Option<i64> {
    let pat = format!("{} ", key);
    let idx = out.find(&pat)?;
    let rest = &out[idx + pat.len()..];
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    num.parse().ok()
}

fn stdin_is_tty() -> bool {
    #[cfg(unix)]
    {
        if let Ok(md) = std::fs::metadata("/proc/self/fd/0") {
            use std::os::unix::fs::FileTypeExt;
            return md.file_type().is_char_device();
        }
        false
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn errno_str(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) => "No such file or directory".to_string(),
        Some(13) => "Permission denied".to_string(),
        Some(1) => "Operation not permitted".to_string(),
        Some(98) => "Address already in use".to_string(),
        Some(111) => "Connection refused".to_string(),
        _ => e.to_string(),
    }
}

fn perl_regex_yesno(joined: &str) -> bool {
    if let Some(i) = joined.find("--yesno") {
        let rest = &joined[i + 7..];
        return rest
            .chars()
            .next()
            .map(|c| c.is_whitespace())
            .unwrap_or(false);
    }
    false
}

/// `$question->template->template` + `->type` — dies when the
/// question has no template (Passthrough.pm lines 181/182 etc.).
fn pt_tag_type(question: &Rc<Question>) -> (String, String) {
    let t = match question.template() {
        Some(t) => t,
        None => {
            eprintln!(
                "Can't call method \"template\" on an undefined value at /usr/share/perl5/Debconf/FrontEnd/Passthrough.pm line 181."
            );
            std::process::exit(255);
        }
    };
    let tag = t.name.clone();
    let typ = t.field("type").unwrap_or_default();
    (tag, typ)
}

// ---- shared helpers ----

/// perl `ucfirst` — ASCII only.
pub fn ucfirst(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// `$question->type` — AUTOLOAD → config field 'type' else template type.
pub fn question_type(question: &Rc<Question>) -> String {
    if let Some(v) = question.field("type") {
        if !v.is_empty() {
            return v;
        }
    }
    question
        .template()
        .and_then(|t| t.field("type"))
        .unwrap_or_default()
}

/// `$question->$field` AUTOLOAD dispatch.
pub fn question_field(question: &Rc<Question>, field: &str) -> Option<String> {
    let lc = field.to_ascii_lowercase();
    if let Some(v) = crate::db::config_db().and_then(|d| d.getfield(question.name(), &lc)) {
        return Some(expand_if_needed(question, &lc, v));
    }
    if let Some(t) = question.template() {
        if let Some(v) = t.field(&lc) {
            return Some(expand_if_needed(question, &lc, v));
        }
    }
    None
}

fn expand_if_needed(q: &Rc<Question>, field: &str, v: String) -> String {
    let fl = field.to_ascii_lowercase();
    let is_desc_choices = ["description", "extended_description", "choices"]
        .iter()
        .any(|p| fl.starts_with(&format!("{}-", p)));
    if is_desc_choices {
        q.expand_vars(&v)
    } else {
        v
    }
}

/// Passthrough env init — `init_fh_from_env` (croak = die + location).
fn init_fh_from_env() -> Result<Passthrough, String> {
    if let Ok(sock) = std::env::var("DEBCONF_PIPE") {
        return match std::os::unix::net::UnixStream::connect(&sock) {
            Ok(s) => {
                let r = s.try_clone().map_err(|e| {
                    format!(
                        "Cannot connect to {}: {} at /usr/share/perl5/Debconf/FrontEnd/Passthrough.pm line 51.",
                        sock,
                        errno_str(&e)
                    )
                })?;
                Ok(Passthrough {
                    read: BufReader::new(Box::new(r) as Box<dyn Read>),
                    write: Box::new(s) as Box<dyn Write>,
                    same_handle: true,
                })
            }
            Err(e) => Err(format!(
                "Cannot connect to {}: {} at /usr/share/perl5/Debconf/FrontEnd/Passthrough.pm line 51.",
                sock,
                errno_str(&e)
            )),
        };
    }
    if let (Ok(rfd), Ok(wfd)) = (
        std::env::var("DEBCONF_READFD"),
        std::env::var("DEBCONF_WRITEFD"),
    ) {
        let rnum = perl_int_env(&rfd);
        let wnum = perl_int_env(&wfd);
        let rfile = open_proc_fd(rnum).ok_or_else(|| {
            format!(
                "Failed to open fd {}: {} at /usr/share/perl5/Debconf/FrontEnd/Passthrough.pm line 57.",
                rfd, "Bad file descriptor"
            )
        })?;
        let wfile = open_proc_fd(wnum).ok_or_else(|| {
            format!(
                "Failed to open fd {}: {} at /usr/share/perl5/Debconf/FrontEnd/Passthrough.pm line 59.",
                wfd, "Bad file descriptor"
            )
        })?;
        return Ok(Passthrough {
            read: BufReader::new(Box::new(rfile) as Box<dyn Read>),
            write: Box::new(wfile) as Box<dyn Write>,
            same_handle: rnum == wnum,
        });
    }
    Err("Neither DEBCONF_PIPE nor DEBCONF_READFD and DEBCONF_WRITEFD were set\n".to_string())
}

/// perl `int($ENV{...})` — leading-numeric parse, 0 on garbage.
fn perl_int_env(s: &str) -> i32 {
    let t = s.trim_start();
    let mut end = 0;
    for (i, c) in t.char_indices() {
        if (c == '+' || c == '-') && i == 0 {
            end = i + 1;
            continue;
        }
        if c.is_ascii_digit() {
            end = i + 1;
        } else {
            break;
        }
    }
    t[..end].parse().unwrap_or(0)
}

fn open_proc_fd(fd: i32) -> Option<std::fs::File> {
    if fd < 0 {
        return None;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/proc/self/fd/{}", fd))
        .ok()
}
