//! sigmaos-debconf-communicate — debconf frontend/backend driver.
//!
//! Speaks the debconf wire protocol on stdin/stdout. With no question
//! database supplied it acts as a noninteractive frontend: answers from
//! the selections store or template defaults, returns COMMAND 30 (success)
//! after GO, honoring SET/GET against the selections db.

use sigmaos_debconf::{load_selections, set_selection, BackendReply, FrontendCmd};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut sels = match load_selections() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("debconf-communicate: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _ = args; // reserved: --templates FILE, --frontend X
    let res = sigmaos_debconf::run_session(|cmd| match cmd {
        FrontendCmd::Version(_) => BackendReply::Version(2),
        FrontendCmd::Capabilities(_) => {
            BackendReply::Capabilities(vec!["escape".into(), "utf8".into()])
        }
        FrontendCmd::InputMenu(k, p, t) => BackendReply::InputMenu(k.clone(), *p, vec![t.clone()]),
        FrontendCmd::InputText(k, p, t) => BackendReply::InputText(k.clone(), *p, t.clone()),
        FrontendCmd::InputBoolean(k, p) => BackendReply::InputBoolean(k.clone(), *p),
        FrontendCmd::InputNote(k, t) => BackendReply::InputNote(format!("{k} {t}")),
        FrontendCmd::InputPassword(k, p, _) => BackendReply::InputPassword(k.clone(), *p),
        FrontendCmd::Go => BackendReply::Progress("START 0 1 STEP 1".into()),
        FrontendCmd::Progress(p) => BackendReply::Progress(p.clone()),
        FrontendCmd::Set(k, v) => {
            // k is "package question"
            let mut it = k.splitn(2, ' ');
            let pkg = it.next().unwrap_or("");
            let q = it.next().unwrap_or("");
            set_selection(&mut sels, pkg, q, v, "");
            BackendReply::Set(v.clone())
        }
        FrontendCmd::Get(k, _v) => {
            let mut it = k.splitn(2, ' ');
            let pkg = it.next().unwrap_or("");
            let q = it.next().unwrap_or("");
            let val = sigmaos_debconf::get_selection(&sels, pkg, q)
                .unwrap_or("")
                .to_string();
            BackendReply::Get(val)
        }
        FrontendCmd::Quit(c) => BackendReply::Quit(*c),
        FrontendCmd::Raw(s) => BackendReply::Raw(s.clone()),
    });
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("debconf-communicate: {e}");
            ExitCode::FAILURE
        }
    }
}
