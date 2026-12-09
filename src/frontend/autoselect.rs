//! `Debconf::AutoSelect` — `make_frontend` / `make_confmodule`.

use super::confmodule::ConfModule;
use super::frontend::Frontend;
use super::{debug, warn};
use crate::db::config as dbconf;
use std::cell::RefCell;
use std::rc::Rc;

/// elementtype for a frontend class name — perl regex on class name.
fn elementtype_of(kind: &str) -> &'static str {
    match kind {
        "Noninteractive" => "Noninteractive",
        "Passthrough" => "Passthrough",
        "Teletype" => "Teletype",
        "ScreenSize" => "ScreenSize",
        "Dialog" => "Dialog",
        "Editor" => "Editor",
        "Gnome" => "Gnome",
        "Kde" => "Kde",
        "Web" => "Web",
        "Readline" => "Teletype", // Readline::elementtype → 'Teletype'
        "Text" => "Teletype",
        _ => "Noninteractive",
    }
}

/// `eval { use Debconf::FrontEnd::$trytype; ->new }` — init attempt.
/// Returns Err(die-message-without-newline-suffix-stripped) on failure.
fn try_frontend(kind: &str) -> Result<Frontend, String> {
    super::eval_tick();
    let mut f = Frontend::new(elementtype_of(kind));
    // keep perl class name for init dispatch but elementtype for
    // elements — store class in `extra` for reference.
    f.extra.insert("class".to_string(), kind.to_string());
    match kind {
        "Noninteractive" => {
            f.noninteractive_init();
            Ok(f)
        }
        "Passthrough" => f.passthrough_init().map(|_| f),
        "Teletype" => {
            f.teletype_init();
            Ok(f)
        }
        "Dialog" => f.dialog_init().map(|_| f),
        "Editor" => {
            f.editor_init();
            Ok(f)
        }
        "Readline" => f.readline_init().map(|_| f),
        "Text" => f.readline_init().map(|_| f), // Text extends Readline
        "Gnome" => f.gnome_init().map(|_| f),
        "Kde" => f.kde_init().map(|_| f),
        "Web" => f.web_init().map(|_| f),
        _ => Err(super::eval_err_text(&format!("FrontEnd::{}", kind))),
    }
}

/// `make_frontend` — AutoSelect fallback loop.
/// Dies (exit 255) when no frontend initializes.
pub fn make_frontend() -> Rc<RefCell<Frontend>> {
    let mut starttype = String::new();
    // perl `my $type` persists across calls — single call per process.
    if starttype.is_empty() {
        starttype = dbconf::frontend();
        if starttype
            .chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false)
        {
            // Debconf::Log::warn — "debconf: ..." unless nowarnings=yes.
            warn(&[
                "Please do not capitalize the first letter of the debconf frontend.".to_string(),
            ]);
        }
        starttype = ucfirst(&starttype);
    }
    let mut showfallback = false;
    let mut last_err = String::new();
    for trytype in fallback_chain_vec(&starttype) {
        if !showfallback {
            debug("user", &[format!("trying frontend {}", trytype)]);
        } else {
            warn(&[super::gettext(&format!(
                "falling back to frontend: {}",
                trytype
            ))]);
        }
        match try_frontend(&trytype) {
            Ok(f) => {
                return Rc::new(RefCell::new(f));
            }
            Err(e) => {
                warn(&[super::gettext(&format!(
                    "unable to initialize frontend: {}",
                    trytype
                ))]);
                // $@ =~ s/\n.*//s — first line only
                let first = e.split('\n').next().unwrap_or("").to_string();
                warn(&[format!("({})", first)]);
                last_err = first;
                showfallback = true;
            }
        }
    }
    // die sprintf("Unable to start a frontend: %s", $@)
    eprintln!(
        "Unable to start a frontend: {} at /usr/share/perl5/Debconf/AutoSelect.pm line 84.",
        last_err
    );
    std::process::exit(255);
}

fn fallback_inner(starttype: &str) -> Vec<&'static str> {
    match starttype {
        "Kde" => vec!["Qt", "Dialog", "Readline", "Teletype"],
        "Qt" => vec!["Dialog", "Readline", "Teletype"],
        "Gnome" => vec!["Dialog", "Readline", "Teletype"],
        "Web" => vec!["Dialog", "Readline", "Teletype"],
        "Dialog" => vec!["Readline", "Teletype"],
        "Gtk" => vec!["Dialog", "Readline", "Teletype"],
        "Readline" => vec!["Teletype", "Dialog"],
        "Editor" => vec!["Readline", "Teletype"],
        "Slang" => vec!["Dialog", "Readline", "Teletype"],
        "Text" => vec!["Readline", "Teletype", "Dialog"],
        _ => vec![],
    }
}

fn fallback_chain_vec(starttype: &str) -> Vec<String> {
    let mut v = vec![starttype.to_string()];
    v.extend(fallback_inner(starttype).iter().map(|s| s.to_string()));
    v.push("Noninteractive".to_string());
    v
}

fn ucfirst(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// `make_confmodule(@command)` — ConfModule + optional startup.
pub fn make_confmodule(command: &[String]) -> ConfModule {
    // uses the package-global $frontend set by make_frontend
    let fe = current_frontend();
    let mut cm = ConfModule::new(fe);
    if !command.is_empty() {
        if let Err(e) = cm.startup(command) {
            eprint!("{}", e);
            std::process::exit(1);
        }
    }
    cm
}

thread_local! {
    static FRONTEND: RefCell<Option<Rc<RefCell<Frontend>>>> = const { RefCell::new(None) };
}

pub fn set_frontend(f: Rc<RefCell<Frontend>>) {
    FRONTEND.with(|x| *x.borrow_mut() = Some(f));
}

fn current_frontend() -> Rc<RefCell<Frontend>> {
    FRONTEND.with(|x| {
        x.borrow()
            .clone()
            .expect("make_confmodule before make_frontend")
    })
}
