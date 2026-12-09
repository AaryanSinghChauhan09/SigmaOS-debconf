//! sigmaos-debconf — debconf configuration system.
//!
//! Implements the debconf frontend/backend wire protocol (VERSION/CAPB/
//! INPUT*/GO/PROGRESS/COMMAND/STATUS), the selections database
//! (config.dat format), and a question database reader.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

// ---------------- protocol ----------------

/// Commands a frontend sends to the backend (one per line).
#[derive(Debug, Clone, PartialEq)]
pub enum FrontendCmd {
    Version(u32),
    Capabilities(Vec<String>),
    InputMenu(String, u32, String),
    InputText(String, u32, String),
    InputBoolean(String, u32),
    InputNote(String, String),
    InputPassword(String, u32, String),
    Go,
    Progress(String),
    Set(String, String),
    Get(String, String),
    Quit(u32),
    /// Raw/unknown line preserved verbatim
    Raw(String),
}

impl FrontendCmd {
    /// Serialize to the wire form.
    pub fn encode(&self) -> String {
        match self {
            FrontendCmd::Version(v) => format!("VERSION {v}"),
            FrontendCmd::Capabilities(c) => format!("CAPB {}", c.join(" ")),
            FrontendCmd::InputMenu(k, p, t) => format!("INPUTMENU {k} {p} {t}"),
            FrontendCmd::InputText(k, p, t) => format!("INPUTTEXT {k} {p} {t}"),
            FrontendCmd::InputBoolean(k, p) => format!("INPUTBOOLEAN {k} {p}"),
            FrontendCmd::InputNote(k, t) => format!("INPUTNOTE {k} {t}"),
            FrontendCmd::InputPassword(k, p, t) => format!("INPUTPASSWORD {k} {p} {t}"),
            FrontendCmd::Go => "GO".into(),
            FrontendCmd::Progress(p) => format!("PROGRESS {p}"),
            FrontendCmd::Set(k, v) => format!("SET {k} {v}"),
            FrontendCmd::Get(k, v) => format!("GET {k} {v}"),
            FrontendCmd::Quit(c) => format!("QUIT {c}"),
            FrontendCmd::Raw(s) => s.clone(),
        }
    }

    /// Parse a wire line into a command.
    pub fn parse(line: &str) -> Self {
        let (head, rest) = line.split_once(' ').unwrap_or((line, ""));
        match head {
            "VERSION" => FrontendCmd::Version(rest.trim().parse().unwrap_or(0)),
            "CAPB" => FrontendCmd::Capabilities(
                line[5..]
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect(),
            ),
            "INPUTMENU" => {
                let mut p = rest.splitn(2, ' ');
                let k = p.next().unwrap_or("").to_string();
                let (pri, t) = match p.next() {
                    Some(x) => {
                        let mut q = x.splitn(2, ' ');
                        (
                            q.next().unwrap_or("0").parse().unwrap_or(0),
                            q.next().unwrap_or("").to_string(),
                        )
                    }
                    None => (0, String::new()),
                };
                FrontendCmd::InputMenu(k, pri, t)
            }
            "INPUTTEXT" => {
                let mut p = rest.splitn(2, ' ');
                let k = p.next().unwrap_or("").to_string();
                let (pri, t) = match p.next() {
                    Some(x) => {
                        let mut q = x.splitn(2, ' ');
                        (
                            q.next().unwrap_or("0").parse().unwrap_or(0),
                            q.next().unwrap_or("").to_string(),
                        )
                    }
                    None => (0, String::new()),
                };
                FrontendCmd::InputText(k, pri, t)
            }
            "INPUTBOOLEAN" => {
                let mut p = rest.rsplitn(2, ' ');
                let pri = p.next().unwrap_or("0").parse().unwrap_or(0);
                let k = p.next().unwrap_or("").to_string();
                FrontendCmd::InputBoolean(k, pri)
            }
            "INPUTNOTE" => {
                let mut p = rest.splitn(2, ' ');
                FrontendCmd::InputNote(
                    p.next().unwrap_or("").to_string(),
                    p.next().unwrap_or("").to_string(),
                )
            }
            "INPUTPASSWORD" => {
                let mut p = rest.splitn(3, ' ');
                let k = p.next().unwrap_or("").to_string();
                let pri = p.next().unwrap_or("0").parse().unwrap_or(0);
                FrontendCmd::InputPassword(k, pri, p.next().unwrap_or("").to_string())
            }
            "GO" => FrontendCmd::Go,
            "PROGRESS" => FrontendCmd::Progress(rest.trim().to_string()),
            "SET" => {
                // SET <package> <question> <value...>
                let mut p = rest.splitn(3, ' ');
                let pkg = p.next().unwrap_or("");
                let q = p.next().unwrap_or("");
                let key = format!("{pkg} {q}");
                FrontendCmd::Set(key, p.next().unwrap_or("").to_string())
            }
            "GET" => {
                // GET <package> <question>
                let mut p = rest.splitn(3, ' ');
                let pkg = p.next().unwrap_or("");
                let q = p.next().unwrap_or("");
                FrontendCmd::Get(format!("{pkg} {q}"), String::new())
            }
            "QUIT" => FrontendCmd::Quit(rest.trim().parse().unwrap_or(0)),
            _ => FrontendCmd::Raw(line.to_string()),
        }
    }
}

/// Backend replies to the frontend.
#[derive(Debug, Clone, PartialEq)]
pub enum BackendReply {
    Version(u32),
    Capabilities(Vec<String>),
    InputMenu(String, u32, Vec<String>),
    InputText(String, u32, String),
    InputBoolean(String, u32),
    InputNote(String),
    InputPassword(String, u32),
    Go,
    Progress(String),
    Set(String),
    Get(String),
    Data(String),
    Error(String),
    Quit(u32),
    Raw(String),
}

impl BackendReply {
    pub fn encode(&self) -> String {
        match self {
            BackendReply::Version(v) => format!("VERSION {v}"),
            BackendReply::Capabilities(c) => format!("CAPB {}", c.join(" ")),
            BackendReply::InputMenu(k, p, opts) => {
                format!("INPUTMENU {k} {p} {}", opts.join(" "))
            }
            BackendReply::InputText(k, p, t) => format!("INPUTTEXT {k} {p} {t}"),
            BackendReply::InputBoolean(k, p) => format!("INPUTBOOLEAN {k} {p}"),
            BackendReply::InputNote(t) => format!("INPUTNOTE {t}"),
            BackendReply::InputPassword(k, p) => format!("INPUTPASSWORD {k} {p}"),
            BackendReply::Go => "GO".into(),
            BackendReply::Progress(p) => format!("PROGRESS {p}"),
            BackendReply::Set(v) => format!("SET {v}"),
            BackendReply::Get(v) => format!("GET {v}"),
            BackendReply::Data(d) => format!("DATA {d}"),
            BackendReply::Error(e) => format!("ERROR {e}"),
            BackendReply::Quit(c) => format!("QUIT {c}"),
            BackendReply::Raw(s) => s.clone(),
        }
    }

    pub fn parse(line: &str) -> Self {
        let (head, rest) = line.split_once(' ').unwrap_or((line, ""));
        match head {
            "VERSION" => BackendReply::Version(rest.trim().parse().unwrap_or(0)),
            "CAPB" => BackendReply::Capabilities(
                line[5..]
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect(),
            ),
            "INPUTMENU" => {
                let mut p = rest.splitn(2, ' ');
                let k = p.next().unwrap_or("").to_string();
                let (pri, opts) = match p.next() {
                    Some(x) => {
                        let mut q = x.splitn(2, ' ');
                        (
                            q.next().unwrap_or("0").parse().unwrap_or(0),
                            q.next()
                                .unwrap_or("")
                                .split(' ')
                                .map(|s| s.to_string())
                                .collect(),
                        )
                    }
                    None => (0, vec![]),
                };
                BackendReply::InputMenu(k, pri, opts)
            }
            "INPUTTEXT" => {
                let mut p = rest.splitn(2, ' ');
                let k = p.next().unwrap_or("").to_string();
                let (pri, t) = match p.next() {
                    Some(x) => {
                        let mut q = x.splitn(2, ' ');
                        (
                            q.next().unwrap_or("0").parse().unwrap_or(0),
                            q.next().unwrap_or("").to_string(),
                        )
                    }
                    None => (0, String::new()),
                };
                BackendReply::InputText(k, pri, t)
            }
            "INPUTBOOLEAN" => {
                let mut p = rest.rsplitn(2, ' ');
                let pri = p.next().unwrap_or("0").parse().unwrap_or(0);
                let k = p.next().unwrap_or("").to_string();
                BackendReply::InputBoolean(k, pri)
            }
            "INPUTNOTE" => BackendReply::InputNote(rest.to_string()),
            "INPUTPASSWORD" => {
                let mut p = rest.splitn(2, ' ');
                let k = p.next().unwrap_or("").to_string();
                let pri = p.next().unwrap_or("0").parse().unwrap_or(0);
                BackendReply::InputPassword(k, pri)
            }
            "GO" => BackendReply::Go,
            "PROGRESS" => BackendReply::Progress(rest.trim().to_string()),
            "SET" => BackendReply::Set(rest.trim().to_string()),
            "GET" => BackendReply::Get(rest.trim().to_string()),
            "DATA" => BackendReply::Data(rest.to_string()),
            "ERROR" => BackendReply::Error(rest.to_string()),
            "QUIT" => BackendReply::Quit(rest.trim().parse().unwrap_or(0)),
            _ => BackendReply::Raw(line.to_string()),
        }
    }
}

/// A minimal frontend/backend session driver over stdin/stdout.
/// Reads FrontendCmd lines, dispatches to a handler producing BackendReply
/// lines. Useful for scripting debconf frontends.
pub fn run_session<F>(mut handler: F) -> io::Result<()>
where
    F: FnMut(&FrontendCmd) -> BackendReply,
{
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd = FrontendCmd::parse(trimmed);
        let reply = handler(&cmd);
        writeln!(out, "{}", reply.encode())?;
        out.flush()?;
        if matches!(cmd, FrontendCmd::Quit(_)) {
            break;
        }
    }
    Ok(())
}

// ---------------- selections store ----------------

/// Path helpers for the selections database (debconf config.dat).
pub fn selections_paths() -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/var/lib/debconf/config.dat"),
        PathBuf::from("/etc/debconf.conf"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        v.push(PathBuf::from(home).join(".debconf/config.dat"));
    }
    v
}

/// Parse the config.dat selections format:
/// ```text
/// Package: foo
/// Question: bar/baz
/// Type: select
/// Value: qux
/// Owners: foo
/// ```
/// Blocks separated by blank lines; '*' prefix marks the current value.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub package: String,
    pub question: String,
    pub qtype: String,
    pub value: String,
    pub owners: String,
}

pub fn parse_selections(text: &str) -> Vec<Selection> {
    let mut out = Vec::new();
    let mut cur: Option<Selection> = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "Package" => {
                    if let Some(s) = cur.take() {
                        out.push(s);
                    }
                    cur = Some(Selection {
                        package: v.to_string(),
                        question: String::new(),
                        qtype: String::new(),
                        value: String::new(),
                        owners: String::new(),
                    });
                }
                "Question" => {
                    if let Some(s) = &mut cur {
                        s.question = v.to_string();
                    }
                }
                "Type" => {
                    if let Some(s) = &mut cur {
                        s.qtype = v.to_string();
                    }
                }
                "Value" => {
                    if let Some(s) = &mut cur {
                        s.value = v.trim_start_matches('*').trim().to_string();
                    }
                }
                "Owners" => {
                    if let Some(s) = &mut cur {
                        s.owners = v.to_string();
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(s) = cur.take() {
        out.push(s);
    }
    out
}

/// Serialize selections back to config.dat format.
pub fn format_selections(sels: &[Selection]) -> String {
    let mut out = String::new();
    for s in sels {
        out.push_str(&format!("Package: {}\n", s.package));
        out.push_str(&format!("Question: {}\n", s.question));
        out.push_str(&format!("Type: {}\n", s.qtype));
        out.push_str(&format!("Value: * {}\n", s.value));
        out.push_str(&format!("Owners: {}\n\n", s.owners));
    }
    out
}

/// Load and merge selections from all readable paths; later paths
/// (per-user config.dat) override earlier (system) entries.
pub fn load_selections() -> Result<Vec<Selection>, io::Error> {
    let mut merged: Vec<Selection> = Vec::new();
    for p in selections_paths() {
        if let Ok(text) = fs::read_to_string(&p) {
            for s in parse_selections(&text) {
                set_selection(&mut merged, &s.package, &s.question, &s.value, &s.qtype);
                // preserve owners of the newest entry
                if let Some(m) = merged
                    .iter_mut()
                    .find(|m| m.package == s.package && m.question == s.question)
                {
                    m.owners = s.owners.clone();
                }
            }
        }
    }
    Ok(merged)
}

/// Keyed lookup: "package question" -> value.
pub fn get_selection<'a>(sels: &'a [Selection], package: &str, question: &str) -> Option<&'a str> {
    sels.iter()
        .find(|s| s.package == package && s.question == question)
        .map(|s| s.value.as_str())
}

/// Upsert a selection value.
pub fn set_selection(
    sels: &mut Vec<Selection>,
    package: &str,
    question: &str,
    value: &str,
    qtype: &str,
) {
    if let Some(s) = sels
        .iter_mut()
        .find(|s| s.package == package && s.question == question)
    {
        s.value = value.to_string();
        if !qtype.is_empty() {
            s.qtype = qtype.to_string();
        }
    } else {
        sels.push(Selection {
            package: package.to_string(),
            question: question.to_string(),
            qtype: qtype.to_string(),
            value: value.to_string(),
            owners: package.to_string(),
        });
    }
}

/// In-memory question database: template -> choices for a question key.
#[derive(Debug, Default)]
pub struct QuestionDb {
    /// (package, question) -> rendered template
    templates: BTreeMap<(String, String), String>,
}

impl QuestionDb {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn insert(&mut self, package: &str, question: &str, template: &str) {
        self.templates.insert(
            (package.to_string(), question.to_string()),
            template.to_string(),
        );
    }
    pub fn get(&self, package: &str, question: &str) -> Option<&str> {
        self.templates
            .get(&(package.to_string(), question.to_string()))
            .map(|s| s.as_str())
    }
    pub fn len(&self) -> usize {
        self.templates.len()
    }
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }
}

/// A structured debconf template stanza: the `Template:` header plus
/// the `Type:`, `Choices:`, `Default:` and `Description:` fields,
/// matching the real .templates format.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionTemplate {
    pub package: String,
    pub question: String,
    pub qtype: String,
    pub choices: Vec<String>,
    pub default: String,
    /// Description body (first line + continuation lines).
    pub description: String,
}

impl QuestionTemplate {
    /// Parse field lines of one template stanza (everything after the
    /// `Template:` line, up to the blank-line separator).
    fn from_fields(pkg: &str, ques: &str, body: &str) -> Self {
        let mut qtype = String::new();
        let mut choices = Vec::new();
        let mut default = String::new();
        let mut description = String::new();
        let mut in_description = false;
        for line in body.lines() {
            if let Some(rest) = line.strip_prefix("Type:") {
                qtype = rest.trim().to_string();
                in_description = false;
            } else if let Some(rest) = line.strip_prefix("Choices:") {
                choices = rest
                    .split(',')
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty())
                    .collect();
                in_description = false;
            } else if let Some(rest) = line.strip_prefix("Default:") {
                default = rest.trim().to_string();
                in_description = false;
            } else if let Some(rest) = line.strip_prefix("Description:") {
                description = rest.trim().to_string();
                in_description = true;
            } else if !line.starts_with(' ') && !line.starts_with('\t') && line.contains(':') {
                // any other "Field:" line ends the description body
                in_description = false;
            } else if in_description {
                let t = line.trim();
                if !t.is_empty() {
                    if !description.is_empty() {
                        description.push('\n');
                    }
                    description.push_str(t);
                }
            }
        }
        Self {
            package: pkg.to_string(),
            question: ques.to_string(),
            qtype,
            choices,
            default,
            description,
        }
    }
}

/// Parse .templates text into structured [`QuestionTemplate`]s.
/// Each stanza begins with `Template: <pkg> <question>/<name>`.
pub fn parse_question_templates(text: &str) -> Vec<QuestionTemplate> {
    let mut out = Vec::new();
    let mut pkg = String::new();
    let mut ques = String::new();
    let mut body = String::new();
    let mut have_template = false;
    let flush = |out: &mut Vec<QuestionTemplate>, pkg: &str, ques: &str, body: &str, have: bool| {
        if have && !body.trim().is_empty() {
            out.push(QuestionTemplate::from_fields(pkg, ques, body));
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Template:") {
            flush(&mut out, &pkg, &ques, &body, have_template);
            let parts: Vec<&str> = rest.split_whitespace().collect();
            pkg = parts.first().copied().unwrap_or("").to_string();
            ques = parts.get(1).copied().unwrap_or("").to_string();
            body.clear();
            have_template = true;
        } else if have_template {
            if line.trim().is_empty() {
                flush(&mut out, &pkg, &ques, &body, have_template);
                have_template = false;
            } else {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    flush(&mut out, &pkg, &ques, &body, have_template);
    out
}

/// Parse a debconf .templates file into (package, question, template)
/// triples. Sections start with "Template: <pkg> <question>/<name>".
pub fn parse_templates(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut pkg = String::new();
    let mut ques = String::new();
    let mut template = String::new();
    let mut in_template = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Template:") {
            // flush previous
            if !template.is_empty() {
                out.push((pkg.clone(), ques.clone(), template.trim().to_string()));
            }
            let parts: Vec<&str> = rest.split_whitespace().collect();
            pkg = parts.first().copied().unwrap_or("").to_string();
            ques = parts.get(1).copied().unwrap_or("").to_string();
            template = String::new();
            in_template = true;
        } else if in_template {
            if line.trim().is_empty() {
                if !template.is_empty() {
                    out.push((pkg.clone(), ques.clone(), template.trim().to_string()));
                    template = String::new();
                }
                in_template = false;
            } else {
                template.push_str(line);
                template.push('\n');
            }
        }
    }
    if !template.is_empty() {
        out.push((pkg.clone(), ques.clone(), template.trim().to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_roundtrip() {
        let c = FrontendCmd::InputMenu("pkg/ques".into(), 10, "Choose".into());
        let line = c.encode();
        assert_eq!(FrontendCmd::parse(&line), c);
        let r = BackendReply::InputBoolean("pkg/ques".into(), 20);
        assert_eq!(BackendReply::parse(&r.encode()), r);
        let v = FrontendCmd::Version(2);
        assert_eq!(FrontendCmd::parse(&v.encode()), v);
        let q = FrontendCmd::Quit(30);
        assert_eq!(FrontendCmd::parse(&q.encode()), q);
    }

    #[test]
    fn selections_parse_format() {
        let text = "Package: foo\nQuestion: bar/baz\nType: select\nValue: * qux\nOwners: foo\n\nPackage: a\nQuestion: b/c\nType: boolean\nValue: * true\nOwners: a\n";
        let sels = parse_selections(text);
        assert_eq!(sels.len(), 2);
        assert_eq!(sels[0].value, "qux");
        let back = format_selections(&sels);
        let sels2 = parse_selections(&back);
        assert_eq!(sels, sels2);
    }

    #[test]
    fn set_get_selection() {
        let mut sels = Vec::new();
        set_selection(&mut sels, "p", "q/r", "v", "text");
        assert_eq!(get_selection(&sels, "p", "q/r"), Some("v"));
        set_selection(&mut sels, "p", "q/r", "w", "");
        assert_eq!(get_selection(&sels, "p", "q/r"), Some("w"));
        assert_eq!(sels.len(), 1);
    }

    #[test]
    fn structured_templates_parse() {
        let t = "Template: foo bar/baz\nType: select\nChoices: a, b, c\nDefault: b\nDescription: pick one\n extended line\nOther-Field: x\n ignored\n\nTemplate: foo qux/quux\nType: boolean\nDescription: yes?\n";
        let v = parse_question_templates(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].package, "foo");
        assert_eq!(v[0].question, "bar/baz");
        assert_eq!(v[0].qtype, "select");
        assert_eq!(v[0].choices, vec!["a", "b", "c"]);
        assert_eq!(v[0].default, "b");
        assert_eq!(v[0].description, "pick one\nextended line");
        assert_eq!(v[1].qtype, "boolean");
        assert!(v[1].description.contains("yes?"));
    }

    #[test]
    fn templates_parse() {
        let t = "Template: foo bar/baz\nType: select\nChoices: a, b\nDescription: pick one\n extended\n\nTemplate: foo qux/quux\nType: boolean\nDescription: yes?\n";
        let v = parse_templates(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "foo");
        assert_eq!(v[0].1, "bar/baz");
        assert!(v[0].2.contains("pick one"));
    }
}
