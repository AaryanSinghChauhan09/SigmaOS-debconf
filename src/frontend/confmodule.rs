//! `Debconf::ConfModule` — the debconf protocol engine used by both
//! `debconf-communicate` (server mode: stdin/stdout) and `debconf`
//! (client mode: spawned child via open2).

use super::debug;
use super::element::Element;
use super::encoding;
use super::frontend::{question_field, question_type, Frontend};
use crate::db::config as dbconf;
use crate::db::question::Question;
use crate::db::template::Template;
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;

pub mod codes {
    pub const SUCCESS: i64 = 0;
    pub const ESCAPED_DATA: i64 = 1;
    pub const BADPARAMS: i64 = 10;
    pub const SYNTAXERROR: i64 = 20;
    pub const INPUT_INVISIBLE: i64 = 30;
    pub const VERSION_BAD: i64 = 30;
    pub const GO_BACK: i64 = 30;
    pub const PROGRESSCANCEL: i64 = 30;
    pub const INTERNALERROR: i64 = 100;
}

/// IO handle — server mode uses process stdio, client mode child pipes.
enum Handle {
    Stdin,
    Stdout,
    ChildOut(BufReader<ChildStdout>),
    ChildIn(ChildStdin),
}

pub struct ConfModule {
    pub version: String,
    pub owner: String,
    pub frontend: Rc<RefCell<Frontend>>,
    /// `seen` — question objects marked for seen=true at finish.
    pub seen: Vec<Rc<Question>>,
    pub busy: Vec<String>,
    pub backed_up: bool,
    pub client_capb: Option<Vec<String>>,
    pub exitcode: i64,
    pub caught_sigpipe: i64,
    pub pid: Option<u32>,
    child: Option<Child>,
    read_handle: Option<Handle>,
    write_handle: Option<Handle>,
}

impl ConfModule {
    /// `ConfModule->new(frontend => $frontend)` + init.
    pub fn new(frontend: Rc<RefCell<Frontend>>) -> ConfModule {
        let mut cm = ConfModule {
            version: "2.0".to_string(),
            owner: "unknown".to_string(),
            frontend,
            seen: Vec::new(),
            busy: Vec::new(),
            backed_up: false,
            client_capb: None,
            exitcode: 0,
            caught_sigpipe: 0,
            pid: None,
            child: None,
            read_handle: None,
            write_handle: None,
        };
        cm.init();
        cm
    }

    fn init(&mut self) {
        // version already "2.0"; owner 'unknown' when unset.
        self.frontend.borrow_mut().capb_backup_set(false);
        self.seen = Vec::new();
        self.busy = Vec::new();
        std::env::set_var("DEBIAN_HAS_FRONTEND", "1");
    }

    /// `startup(@command)` — client mode: open2 child.
    pub fn startup(&mut self, command: &[String]) -> Result<(), String> {
        self.frontend.borrow_mut().clear();
        self.busy = Vec::new();
        if command.is_empty() {
            return Err("open2: empty command".to_string());
        }
        let mut cmd = Command::new(&command[0]);
        cmd.args(&command[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{}: {}", command[0], errno_str(&e)))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        self.pid = Some(child.id());
        self.read_handle = Some(Handle::ChildOut(BufReader::new(stdout)));
        self.write_handle = Some(Handle::ChildIn(stdin));
        self.child = Some(child);
        Ok(())
    }

    /// server-mode IO — stdin/stdout.
    pub fn use_stdio(&mut self) {
        self.read_handle = Some(Handle::Stdin);
        self.write_handle = Some(Handle::Stdout);
    }

    /// `communicate` — one request/response cycle. Returns true while
    /// the protocol continues, false at EOF/finish.
    pub fn communicate(&mut self) -> bool {
        let line = match self.read_line() {
            Some(l) => l,
            None => {
                self.finish();
                return false;
            }
        };
        let ret = self.process_command(&line);
        if !self.write_line(&format!("{}\n", ret)) {
            // SIGPIPE handler equivalent.
            self.caught_sigpipe = 128;
            self.finish();
            return false;
        }
        !ret.is_empty()
    }

    fn read_line(&mut self) -> Option<String> {
        match self.read_handle.as_mut() {
            Some(Handle::Stdin) => {
                let mut line = String::new();
                let n = std::io::stdin().read_line(&mut line).ok()?;
                if n == 0 {
                    return None;
                }
                Some(line)
            }
            Some(Handle::ChildOut(out)) => {
                let mut line = String::new();
                match out.read_line(&mut line) {
                    Ok(0) | Err(_) => None,
                    _ => Some(line),
                }
            }
            _ => None,
        }
    }

    fn write_line(&mut self, s: &str) -> bool {
        let r = match self.write_handle.as_mut() {
            Some(Handle::Stdout) => {
                let mut o = std::io::stdout();
                o.write_all(s.as_bytes()).and_then(|_| o.flush()).is_ok()
            }
            Some(Handle::ChildIn(i)) => i.write_all(s.as_bytes()).and_then(|_| i.flush()).is_ok(),
            _ => false,
        };
        r
    }

    /// `escape` — \\ and \n.
    pub fn escape(text: &str) -> String {
        text.replace('\\', "\\\\").replace('\n', "\\n")
    }

    /// `unescape_split` — protocol word splitter honoring \\ escapes.
    /// Returns None-equivalent empty vec when no words (perl returns
    /// empty list → command undef).
    pub fn unescape_split(text: &str) -> Vec<String> {
        // split /(\\.|\s+)/ with capture — reimplement by scanning.
        let mut words = Vec::new();
        let mut word = String::new();
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' && i + 1 < chars.len() {
                let n = chars[i + 1];
                if n == 'n' {
                    word.push('\n');
                } else {
                    word.push(n);
                }
                i += 2;
            } else if c.is_whitespace() {
                // perl \s+ — consume run
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
                words.push(std::mem::take(&mut word));
            } else {
                word.push(c);
                i += 1;
            }
        }
        if !word.is_empty() {
            words.push(word);
        }
        words
    }

    /// `process_command` — dispatch one protocol line.
    /// perl callers chomp before calling; we strip a trailing \n here
    /// so `debug "<-- $_"` sees the chomped line like perl.
    pub fn process_command(&mut self, line: &str) -> String {
        let line = line.strip_suffix('\n').unwrap_or(line);
        debug("developer", &[format!("<-- {}", line)]);
        let (command, params): (Option<String>, Vec<String>) = if self
            .client_capb
            .as_ref()
            .map(|c| c.iter().any(|x| x == "escape"))
            .unwrap_or(false)
        {
            let w = Self::unescape_split(line);
            let mut it = w.into_iter();
            (it.next(), it.collect::<Vec<_>>())
        } else {
            // perl split(' ', $_) — awk-style whitespace split.
            let w = perl_awk_split(line);
            let mut it = w.into_iter();
            (it.next(), it.collect::<Vec<_>>())
        };
        let command = match command {
            Some(c) => c,
            None => {
                let ret = format!(
                    "{} Bad line \"{}\" received from confmodule.",
                    codes::SYNTAXERROR,
                    line
                );
                debug("developer", &[format!("--> {}", ret)]);
                return ret;
            }
        };
        let command = command.to_lowercase();
        if command == "stop" {
            return self.finish();
        }
        let handler = match command.as_str() {
            "input" => Self::command_input,
            "clear" => Self::command_clear,
            "version" => Self::command_version,
            "capb" => Self::command_capb,
            "title" => Self::command_title,
            "settitle" => Self::command_settitle,
            "beginblock" => Self::command_beginblock,
            "endblock" => Self::command_endblock,
            "go" => Self::command_go,
            "get" => Self::command_get,
            "set" => Self::command_set,
            "reset" => Self::command_reset,
            "subst" => Self::command_subst,
            "register" => Self::command_register,
            "unregister" => Self::command_unregister,
            "purge" => Self::command_purge,
            "metaget" => Self::command_metaget,
            "fget" => Self::command_fget,
            "fset" => Self::command_fset,
            "info" => Self::command_info,
            "progress" => Self::command_progress,
            "data" => Self::command_data,
            "visible" => Self::command_visible,
            "exist" => Self::command_exist,
            "x_loadtemplatefile" => Self::command_x_loadtemplatefile,
            _ => {
                let ret = format!(
                    "{} Unsupported command \"{}\" (full line was \"{}\") received from confmodule.",
                    codes::SYNTAXERROR, command, line
                );
                debug("developer", &[format!("--> {}", ret)]);
                return ret;
            }
        };
        let ret = handler(self, &params).join(" ");
        debug("developer", &[format!("--> {}", ret)]);
        let ret = if ret.contains('\n') {
            debug(
                "developer",
                &["Warning: return value is multiline, and would break the debconf protocol. Truncating to first line.".to_string()],
            );
            ret.split('\n').next().unwrap_or("").to_string()
        } else {
            ret
        };
        ret
    }

    /// `finish` — reap child, set seen flags, return ''.
    pub fn finish(&mut self) -> String {
        if let Some(mut c) = self.child.take() {
            let status = c.wait().ok();
            let code = status.as_ref().and_then(|s| s.code()).unwrap_or(0) as i64;
            self.exitcode = if self.caught_sigpipe != 0 {
                self.caught_sigpipe
            } else {
                code
            };
        }
        // second finish(): child already reaped — perl waitpid fails
        // and $? keeps its value, so exitcode is preserved.
        self.caught_sigpipe = 0;
        let seen = std::mem::take(&mut self.seen);
        for q in seen {
            if let Some(real) = Question::get(q.name()) {
                real.set_flag("seen", "true");
            }
        }
        String::new()
    }

    // ---- command handlers ----

    fn command_input(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let priority = &args[0];
        let question_name = &args[1];
        let question = match Question::get(question_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("\"{}\" doesn't exist", question_name),
                ]
            }
        };
        if !crate::db::priority::valid(priority) {
            return vec![
                codes::SYNTAXERROR.to_string(),
                format!("\"{}\" is not a valid priority", priority),
            ];
        }
        question.set_priority_obj(Some(priority));

        let qtype = question_type(&question);
        let mut visible = true;
        if qtype != "error" {
            if !crate::db::priority::high_enough(priority) {
                visible = false;
            }
            // $visible='' if !reshow && seen eq 'true'
            if !dbconf::perl_truthy(&dbconf::autoload_field("reshow"))
                && question.flag("seen").as_deref() == Some("true")
            {
                visible = false;
            }
        }
        let mut markseen = visible;
        if visible && !self.frontend.borrow().interactive {
            visible = false;
            markseen = dbconf::noninteractive_seen() == "true";
        }

        let mut element: Option<Rc<RefCell<Element>>> = None;
        if visible {
            element = self.frontend.borrow().makeelement(&question, false);
            match &element {
                None => {
                    return vec![
                        codes::INTERNALERROR.to_string(),
                        "unable to make an input element".to_string(),
                    ]
                }
                Some(e) => {
                    visible = e.borrow().visible();
                }
            }
        }
        if !visible {
            // Noninteractive::makeelement — class-method call, no init.
            let ni = Frontend::new("Noninteractive");
            element = ni.makeelement(&question, true);
            if element.is_none() {
                return vec![
                    codes::INPUT_INVISIBLE.to_string(),
                    "question skipped".to_string(),
                ];
            }
        }
        let element = element.unwrap();
        {
            let mut e = element.borrow_mut();
            e.markseen = markseen;
        }
        self.busy.push(question_name.clone());
        self.frontend.borrow_mut().add(element.clone());
        if element.borrow().visible() {
            vec![
                codes::SUCCESS.to_string(),
                "question will be asked".to_string(),
            ]
        } else {
            vec![
                codes::INPUT_INVISIBLE.to_string(),
                "question skipped".to_string(),
            ]
        }
    }

    fn command_clear(&mut self, args: &[String]) -> Vec<String> {
        if !args.is_empty() {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        self.frontend.borrow_mut().clear();
        self.busy = Vec::new();
        vec![codes::SUCCESS.to_string()]
    }

    fn command_version(&mut self, args: &[String]) -> Vec<String> {
        if args.len() > 1 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        if let Some(v) = args.first() {
            // ConfModule.pm:247/249 — int() re-evaluated per `if`,
            // each warns independently at its own line.
            let iv = super::perl_int_ctx(v, "int", "ConfModule.pm", 246);
            let mv = perl_int(&self.version);
            if iv < mv {
                return vec![
                    codes::VERSION_BAD.to_string(),
                    format!("Version too low ({})", v),
                ];
            }
            let iv = super::perl_int_ctx(v, "int", "ConfModule.pm", 248);
            let mv = perl_int(&self.version);
            if iv > mv {
                return vec![
                    codes::VERSION_BAD.to_string(),
                    format!("Version too high ({})", v),
                ];
            }
        }
        vec![codes::SUCCESS.to_string(), self.version.clone()]
    }

    fn command_capb(&mut self, args: &[String]) -> Vec<String> {
        self.client_capb = Some(args.to_vec());
        if args.iter().any(|a| a == "backup") {
            self.frontend.borrow_mut().capb_backup_set(true);
        } else {
            self.frontend.borrow_mut().capb_backup_set(false);
        }
        let mut capb = vec!["multiselect".to_string(), "escape".to_string()];
        let c = self.frontend.borrow_mut().capb_get();
        capb.push(c);
        let mut ret = vec![codes::SUCCESS.to_string()];
        ret.extend(capb);
        ret
    }

    fn command_title(&mut self, args: &[String]) -> Vec<String> {
        let t = args.join(" ");
        {
            let mut fe = self.frontend.borrow_mut();
            fe.title_set(&t);
            let title = fe.title.clone();
            fe.requested_title = title;
        }
        vec![codes::SUCCESS.to_string()]
    }

    fn command_settitle(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 1 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question = match Question::get(&args[0]) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("\"{}\" doesn't exist", args[0]),
                ]
            }
        };
        {
            let mut fe = self.frontend.borrow_mut();
            if fe.can_settitle() {
                fe.settitle_q(&question);
            } else {
                fe.title_set(&question.description());
            }
            let title = fe.title.clone();
            fe.requested_title = title;
        }
        vec![codes::SUCCESS.to_string()]
    }

    fn command_beginblock(&mut self, _args: &[String]) -> Vec<String> {
        vec![codes::SUCCESS.to_string()]
    }
    fn command_endblock(&mut self, _args: &[String]) -> Vec<String> {
        vec![codes::SUCCESS.to_string()]
    }

    fn command_go(&mut self, args: &[String]) -> Vec<String> {
        if !args.is_empty() {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let ret = self.frontend.borrow_mut().go();
        let any_visible = self
            .frontend
            .borrow()
            .elements
            .iter()
            .any(|e| e.borrow().visible());
        if ret && (!self.backed_up || any_visible) {
            let elements = self.frontend.borrow().elements.clone();
            for e in elements {
                let (q, markseen, val) = {
                    let eb = e.borrow();
                    (eb.question.clone(), eb.markseen, eb.get_value())
                };
                q.set_value_opt(val.as_deref());
                if markseen {
                    self.seen.push(q);
                }
            }
            self.frontend.borrow_mut().clear();
            self.busy = Vec::new();
            self.backed_up = false;
            vec![codes::SUCCESS.to_string(), "ok".to_string()]
        } else {
            self.frontend.borrow_mut().clear();
            self.busy = Vec::new();
            self.backed_up = true;
            vec![codes::GO_BACK.to_string(), "backup".to_string()]
        }
    }

    fn command_get(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 1 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question = match Question::get(&args[0]) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", args[0]),
                ]
            }
        };
        match question.value_opt() {
            Some(value) => {
                if self
                    .client_capb
                    .as_ref()
                    .map(|c| c.iter().any(|x| x == "escape"))
                    .unwrap_or(false)
                {
                    vec![codes::ESCAPED_DATA.to_string(), Self::escape(&value)]
                } else {
                    vec![codes::SUCCESS.to_string(), value]
                }
            }
            None => vec![codes::SUCCESS.to_string(), String::new()],
        }
    }

    fn command_set(&mut self, args: &[String]) -> Vec<String> {
        if args.is_empty() {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question_name = args[0].clone();
        let value = args[1..].join(" ");
        let question = match Question::get(&question_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", question_name),
                ]
            }
        };
        question.set_value(&value);
        vec![codes::SUCCESS.to_string(), "value set".to_string()]
    }

    fn command_reset(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 1 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question = match Question::get(&args[0]) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", args[0]),
                ]
            }
        };
        // $question->value($question->default) — default may be undef.
        let default = question_field(&question, "default");
        question.set_value_opt(default.as_deref());
        question.set_flag("seen", "false");
        vec![codes::SUCCESS.to_string()]
    }

    fn command_subst(&mut self, args: &[String]) -> Vec<String> {
        if args.len() < 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question_name = args[0].clone();
        let variable = args[1].clone();
        let value = args[2..].join(" ");
        let question = match Question::get(&question_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", question_name),
                ]
            }
        };
        match question.variable_set(&variable, &value) {
            Some(_) => vec![codes::SUCCESS.to_string()],
            None => vec![
                codes::INTERNALERROR.to_string(),
                "Substitution failed".to_string(),
            ],
        }
    }

    fn command_register(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let template_name = args[0].clone();
        let name = args[1].clone();
        let tempobj = match Question::get(&template_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("No such template, \"{}\"", template_name),
                ]
            }
        };
        // $tempobj->type — AUTOLOAD.
        let typ = question_field(&tempobj, "type").unwrap_or_default();
        let question = match Question::get(&name) {
            Some(q) => Some(q),
            None => {
                if typ.is_empty() {
                    // Question::new dies "no type given for question"
                    eprintln!("no type given for question at /usr/share/perl5/Debconf/Question.pm line 20.");
                    std::process::exit(255);
                }
                Question::new(name.clone(), &self.owner, &typ)
            }
        };
        let question = match question {
            Some(q) => q,
            None => {
                return vec![
                    codes::INTERNALERROR.to_string(),
                    "Internal error making question".to_string(),
                ]
            }
        };
        if question.addowner_ret(&self.owner, &typ).is_none() {
            return vec![
                codes::INTERNALERROR.to_string(),
                "Internal error adding owner".to_string(),
            ];
        }
        if question.template_set(Some(&template_name)).is_none() {
            return vec![
                codes::INTERNALERROR.to_string(),
                "Internal error setting template".to_string(),
            ];
        }
        vec![codes::SUCCESS.to_string()]
    }

    fn command_unregister(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 1 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let name = args[0].clone();
        let question = match Question::get(&name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", name),
                ]
            }
        };
        if self.busy.iter().any(|b| b == &name) {
            return vec![
                codes::BADPARAMS.to_string(),
                format!("{} is busy, cannot unregister right now", name),
            ];
        }
        question.removeowner(&self.owner);
        vec![codes::SUCCESS.to_string()]
    }

    fn command_purge(&mut self, args: &[String]) -> Vec<String> {
        if !args.is_empty() {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        for q in Question::iterator() {
            q.removeowner(&self.owner);
        }
        vec![codes::SUCCESS.to_string()]
    }

    fn command_metaget(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question_name = args[0].clone();
        let field = args[1].clone();
        let question = match Question::get(&question_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", question_name),
                ]
            }
        };
        let lcfield = field.to_lowercase();
        let fieldval = metaget_field(&question, &lcfield);
        match fieldval {
            Some(v) => {
                if self
                    .client_capb
                    .as_ref()
                    .map(|c| c.iter().any(|x| x == "escape"))
                    .unwrap_or(false)
                {
                    vec![codes::ESCAPED_DATA.to_string(), Self::escape(&v)]
                } else {
                    vec![codes::SUCCESS.to_string(), v]
                }
            }
            // perl: "$question_name doesn't exist" — no quotes here.
            None => vec![
                codes::BADPARAMS.to_string(),
                format!("{} doesn't exist", question_name),
            ],
        }
    }

    fn command_fget(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question = match Question::get(&args[0]) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", args[0]),
                ]
            }
        };
        let flag = args[1].clone();
        vec![
            codes::SUCCESS.to_string(),
            question.flag_call(&flag, None).unwrap_or_default(),
        ]
    }

    fn command_fset(&mut self, args: &[String]) -> Vec<String> {
        if args.len() < 3 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let question_name = args[0].clone();
        let flag = args[1].clone();
        let value = args[2..].join(" ");
        let question = match Question::get(&question_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", question_name),
                ]
            }
        };
        if flag == "seen" {
            let qn = question_name.clone();
            self.seen.retain(|q| q.name() != qn);
        }
        vec![
            codes::SUCCESS.to_string(),
            question.flag_call(&flag, Some(&value)).unwrap_or_default(),
        ]
    }

    fn command_info(&mut self, args: &[String]) -> Vec<String> {
        match args.len() {
            0 => {
                self.frontend.borrow_mut().info_q = None;
            }
            1 => {
                let question = match Question::get(&args[0]) {
                    Some(q) => q,
                    None => {
                        return vec![
                            codes::BADPARAMS.to_string(),
                            format!("\"{}\" doesn't exist", args[0]),
                        ]
                    }
                };
                self.frontend.borrow_mut().info_q = Some(question);
            }
            _ => {
                return vec![
                    codes::SYNTAXERROR.to_string(),
                    "Incorrect number of arguments".to_string(),
                ]
            }
        }
        vec![codes::SUCCESS.to_string()]
    }

    fn command_progress(&mut self, args: &[String]) -> Vec<String> {
        if args.is_empty() {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let subcommand = args[0].to_lowercase();
        let rest = &args[1..];
        let ret: Option<bool> = match subcommand.as_str() {
            "start" => {
                if rest.len() != 3 {
                    return vec![
                        codes::SYNTAXERROR.to_string(),
                        "Incorrect number of arguments".to_string(),
                    ];
                }
                // ConfModule.pm:533 — `$min > $max` numeric compare;
                // non-numeric operands warn right-first.
                let (nmin, okmin) = super::perl_num(&rest[0]);
                let (nmax, okmax) = super::perl_num(&rest[1]);
                if !okmax {
                    super::perl_warn_not_numeric(&rest[1], "numeric gt (>)", "ConfModule.pm", 533);
                }
                if !okmin {
                    super::perl_warn_not_numeric(&rest[0], "numeric gt (>)", "ConfModule.pm", 533);
                }
                if nmin > nmax {
                    return vec![
                        codes::SYNTAXERROR.to_string(),
                        format!("min ({}) > max ({})", rest[0], rest[1]),
                    ];
                }
                let question = match Question::get(&rest[2]) {
                    Some(q) => q,
                    None => {
                        return vec![
                            codes::BADPARAMS.to_string(),
                            format!("{} doesn't exist", rest[2]),
                        ]
                    }
                };
                self.frontend
                    .borrow_mut()
                    .progress_start(&rest[0], &rest[1], &question);
                Some(true)
            }
            "set" => {
                if rest.len() != 1 {
                    return vec![
                        codes::SYNTAXERROR.to_string(),
                        "Incorrect number of arguments".to_string(),
                    ];
                }
                Some(self.frontend.borrow_mut().progress_set(&rest[0]))
            }
            "step" => {
                if rest.len() != 1 {
                    return vec![
                        codes::SYNTAXERROR.to_string(),
                        "Incorrect number of arguments".to_string(),
                    ];
                }
                Some(self.frontend.borrow_mut().progress_step(&rest[0]))
            }
            "info" => {
                if rest.len() != 1 {
                    return vec![
                        codes::SYNTAXERROR.to_string(),
                        "Incorrect number of arguments".to_string(),
                    ];
                }
                let question = match Question::get(&rest[0]) {
                    Some(q) => q,
                    None => {
                        return vec![
                            codes::BADPARAMS.to_string(),
                            format!("{} doesn't exist", rest[0]),
                        ]
                    }
                };
                Some(self.frontend.borrow_mut().progress_info(&question))
            }
            "stop" => {
                if !rest.is_empty() {
                    return vec![
                        codes::SYNTAXERROR.to_string(),
                        "Incorrect number of arguments".to_string(),
                    ];
                }
                self.frontend.borrow_mut().progress_stop_pub();
                Some(true)
            }
            _ => {
                return vec![
                    codes::SYNTAXERROR.to_string(),
                    "Unknown subcommand".to_string(),
                ]
            }
        };
        match ret {
            Some(true) => vec![codes::SUCCESS.to_string(), "OK".to_string()],
            _ => vec![codes::PROGRESSCANCEL.to_string(), "CANCELED".to_string()],
        }
    }

    fn command_data(&mut self, args: &[String]) -> Vec<String> {
        if args.len() < 3 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let template_name = args[0].clone();
        let item = args[1].clone();
        let mut value = args[2..].join(" ");
        // $value =~ s/\\([n"\\])/($1 eq 'n') ? "\n" : $1/eg
        value = unescape_data(&value);
        let tempobj = Template::get(&template_name);
        match tempobj {
            None => {
                if item != "type" {
                    return vec![
                        codes::BADPARAMS.to_string(),
                        format!("Template data field '{}' received before type field", item),
                    ];
                }
                match Template::new(&template_name, &self.owner, &value) {
                    Some(_) => vec![codes::SUCCESS.to_string()],
                    None => vec![
                        codes::INTERNALERROR.to_string(),
                        "Internal error making template".to_string(),
                    ],
                }
            }
            Some(t) => {
                if item == "type" {
                    return vec![
                        codes::BADPARAMS.to_string(),
                        "Template type already set".to_string(),
                    ];
                }
                template_method_dispatch(&t, &item, &value);
                vec![codes::SUCCESS.to_string()]
            }
        }
    }

    fn command_visible(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let _priority = &args[0];
        let question_name = &args[1];
        let question = match Question::get(question_name) {
            Some(q) => q,
            None => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("{} doesn't exist", question_name),
                ]
            }
        };
        // perl AUTOLOAD quirk: ->visible($q,$p) sets a field and
        // returns the question object → always truthy → "true".
        self.frontend.borrow_mut().visible_quirk(&question);
        vec![codes::SUCCESS.to_string(), "true".to_string()]
    }

    fn command_exist(&mut self, args: &[String]) -> Vec<String> {
        if args.len() != 1 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let exists = Question::get(&args[0]).is_some();
        vec![
            codes::SUCCESS.to_string(),
            if exists { "true" } else { "false" }.to_string(),
        ]
    }

    fn command_x_loadtemplatefile(&mut self, args: &[String]) -> Vec<String> {
        if args.is_empty() || args.len() > 2 {
            return vec![
                codes::SYNTAXERROR.to_string(),
                "Incorrect number of arguments".to_string(),
            ];
        }
        let file = args[0].clone();
        let owner = if args.len() == 2 {
            args[1].clone()
        } else {
            self.owner.clone()
        };
        // FileHandle->new($file) — perl opens for read; failure →
        // badparams with $!.
        let data = match std::fs::read(&file) {
            Ok(d) => d,
            Err(e) => {
                return vec![
                    codes::BADPARAMS.to_string(),
                    format!("failed to open {}: {}", file, errno_str(&e)),
                ]
            }
        };
        // Debconf::Template->load($fh, $owner) — full template-file
        // load creating templates+questions. Our Template::load_file
        // returns field triples; the real load creates objects.
        match template_load_file(&data, &owner) {
            Ok(_) => vec![codes::SUCCESS.to_string()],
            Err(e) => {
                let e = e.replace('\n', "\\n");
                vec![codes::INTERNALERROR.to_string(), e]
            }
        }
    }
}

/// metaget field dispatch — `$question->$lcfield()`.
fn metaget_field(q: &Rc<Question>, lcfield: &str) -> Option<String> {
    match lcfield {
        "name" => Some(q.name().to_string()),
        "template" => q.template().map(|t| t.name.clone()),
        "description" => Some(q.description()),
        "extended_description" => Some(q.extended_description()),
        "choices" => Some(q.choices()),
        "value" => q.value_opt(),
        "owners" => {
            let s = q.owners_str();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        }
        "priority" => q.priority_obj(),
        "choices_split" | "value_split" => {
            let v = if lcfield == "choices_split" {
                q.choices_split()
            } else {
                q.value_split()
            };
            v.last().cloned()
        }
        "flag" | "variable" => None, // arg-required methods → undef path
        _ => question_field(q, lcfield),
    }
}

/// perl int() — leading numeric parse.
fn perl_int(s: &str) -> i64 {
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

/// command_data unescape — s/\\([n"\\])/($1 eq 'n') ? "\n" : $1/eg
fn unescape_data(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// perl `split(' ', $str)` — awk-style: skip leading ws, split on
/// ws-runs, drop trailing empty fields.
fn perl_awk_split(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let t = s.trim_start_matches(|c: char| c.is_whitespace());
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            out.push(std::mem::take(&mut cur));
            while chars.peek().map(|c| c.is_whitespace()).unwrap_or(false) {
                chars.next();
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    // perl split drops a trailing empty field — our loop only pushes
    // on ws; "a " → ["a",""]→ we pushed "" at ws then cur empty →
    // pop trailing empty.
    if out.last().map(|s| s.is_empty()).unwrap_or(false) {
        out.pop();
    }
    out
}

/// `$tempobj->$item($value)` — real Template methods shadow AUTOLOAD.
fn template_method_dispatch(t: &Rc<Template>, item: &str, value: &str) {
    match item {
        // Template::clearall — removes every field.
        "clearall" => {
            for f in t.fields() {
                if let Some(d) = crate::db::templates_db() {
                    d.removefield(t.name(), &f);
                }
            }
        }
        // Template::i18n — class method; sets the global flag.
        // perl: $Debconf::Template::i18n = shift (the arg).
        "i18n" => {
            crate::db::template::set_i18n(crate::db::config::perl_truthy(value));
        }
        // template/fields/stringify/load/new/get — arg ignored or
        // would die; AUTOLOAD setter is NOT reached for these names.
        _ => {
            t.set_field(item, &encoding::convert("UTF-8", value));
        }
    }
}

impl Drop for ConfModule {
    /// DESTROY — close handles, TERM the child.
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn errno_str(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) => "No such file or directory".to_string(),
        Some(13) => "Permission denied".to_string(),
        _ => e.to_string(),
    }
}

/// `Debconf::Template->load($fh, $owner)` — parse 822 template
/// paragraphs, creating Template objects. Returns Err(die-message).
fn template_load_file(data: &[u8], owner: &str) -> Result<(), String> {
    // Reuse the record parser then create templates like perl load:
    // each paragraph → Template::new(name, owner, type) + setfields.
    let text = String::from_utf8_lossy(data);
    for para in split_paragraphs(&text) {
        let mut fields: Vec<(String, String)> = Vec::new();
        let mut cur: Option<(String, String)> = None;
        for line in para.lines() {
            if let Some(rest) = line.strip_prefix(' ') {
                if line == " ." {
                    // extended separator — perl handles extended_;
                    // our simplified parser stores extended fields
                    // via the same mechanism as format.rs? For
                    // templates the extended text lands in
                    // extended_<field> fields.
                    continue;
                }
                let _ = rest;
                continue;
            }
            if let Some((f, v)) = line.split_once(':') {
                if let Some(c) = cur.take() {
                    fields.push(c);
                }
                cur = Some((f.trim().to_lowercase(), v.trim().to_string()));
            }
        }
        if let Some(c) = cur.take() {
            fields.push(c);
        }
        let tname = fields
            .iter()
            .find(|(f, _)| f == "template")
            .map(|(_, v)| v.clone());
        let ttype = fields
            .iter()
            .find(|(f, _)| f == "type")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let (tname, ttype) = match (tname, ttype.is_empty()) {
            (Some(n), false) => (n, ttype),
            (Some(n), true) => (n, String::new()),
            _ => continue,
        };
        if let Some(t) = Template::new(&tname, owner, &ttype) {
            for (f, v) in fields {
                if f == "template" || f == "type" {
                    continue;
                }
                t.set_field(&f, &v);
            }
        }
    }
    Ok(())
}

fn split_paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}
