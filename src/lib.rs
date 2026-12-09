//! sigmaos-debconf — debconf configuration system.
//!
//! Implements the debconf frontend/backend wire protocol (VERSION/CAPB/
//! INPUT*/GO/PROGRESS/COMMAND/STATUS), the selections database
//! (config.dat format), and a question database reader.

#![forbid(unsafe_code)]

pub mod db;
pub mod frontend;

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

/// Path of the selections database (config.dat).
///
/// Real debconf resolves this through `/etc/debconf.conf`: the `Config:`
/// directive names a database (usually the `configdb` Stack), whose
/// stanzas declare `Name:`/`Driver:`/`Filename:`. We look up the
/// world-readable `config` database's `Filename:`, defaulting to
/// `/var/cache/debconf/config.dat`.
pub fn debconf_db_dir() -> PathBuf {
    debconf_config_dat()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/var/cache/debconf"))
}

/// Resolve the selections database path from `/etc/debconf.conf`.
pub fn debconf_config_dat() -> PathBuf {
    const DEFAULT: &str = "/var/cache/debconf/config.dat";
    let Ok(text) = fs::read_to_string("/etc/debconf.conf") else {
        return PathBuf::from(DEFAULT);
    };
    // Stanzas are blank-line separated "Key: value" blocks; each begins
    // with `Name:` and may carry `Filename:`. Comments are ignored.
    let mut name = String::new();
    let mut filename = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        let line = line.trim();
        if line.is_empty() {
            if name == "config" && !filename.is_empty() {
                return PathBuf::from(&filename);
            }
            name.clear();
            filename.clear();
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "Name" => name = v.trim().to_string(),
                "Filename" => filename = v.trim().to_string(),
                _ => {}
            }
        }
    }
    PathBuf::from(DEFAULT)
}

/// Path of the selections database (config.dat).
pub fn selections_path() -> PathBuf {
    debconf_config_dat()
}

/// One stanza of the config.dat selections database:
/// ```text
/// Name: pkg/question
/// Template: pkg/question
/// Value: the value          (omitted entirely when unset)
/// Owners: pkg[, pkg...]
/// Flags: seen[, ...]        (optional)
/// Variables:
///  key = value              (indented continuation lines)
/// ```
/// Stanzas are separated by blank lines and sorted by `Name:`.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub package: String,
    pub question: String,
    /// `Template:` field — the template the value was recorded against.
    pub template: String,
    /// `Value:` field. `has_value` distinguishes "unset" (no Value:
    /// line) from an explicitly empty value.
    pub value: String,
    pub has_value: bool,
    pub owners: String,
    pub flags: String,
    /// `Variables:` entries (`key = value`), in file order.
    pub variables: Vec<(String, String)>,
}

/// Split a `pkg/question` key at the first '/'.
fn split_name(name: &str) -> (String, String) {
    match name.split_once('/') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (name.to_string(), String::new()),
    }
}

/// Parse the config.dat selections format (see [`Selection`]).
pub fn parse_selections(text: &str) -> Vec<Selection> {
    let mut out = Vec::new();
    let mut cur: Option<Selection> = None;
    let mut in_variables = false;
    let flush = |cur: &mut Option<Selection>, out: &mut Vec<Selection>| {
        if let Some(s) = cur.take() {
            out.push(s);
        }
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            flush(&mut cur, &mut out);
            in_variables = false;
            continue;
        }
        // Variables: continuation lines are indented "key = value".
        if in_variables && (line.starts_with(' ') || line.starts_with('\t')) {
            if let Some(s) = &mut cur {
                if let Some((k, v)) = line.trim().split_once('=') {
                    s.variables
                        .push((k.trim().to_string(), v.trim().to_string()));
                }
            }
            continue;
        }
        in_variables = false;
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "Name" => {
                    flush(&mut cur, &mut out);
                    let (package, question) = split_name(v);
                    cur = Some(Selection {
                        package,
                        question,
                        template: String::new(),
                        value: String::new(),
                        has_value: false,
                        owners: String::new(),
                        flags: String::new(),
                        variables: Vec::new(),
                    });
                }
                "Template" => {
                    if let Some(s) = &mut cur {
                        s.template = v.to_string();
                    }
                }
                "Value" => {
                    if let Some(s) = &mut cur {
                        s.value = v.to_string();
                        s.has_value = true;
                    }
                }
                "Owners" => {
                    if let Some(s) = &mut cur {
                        s.owners = v.to_string();
                    }
                }
                "Flags" => {
                    if let Some(s) = &mut cur {
                        s.flags = v.to_string();
                    }
                }
                "Variables" if cur.is_some() => in_variables = true,
                _ => {}
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Serialize selections back to config.dat format. Stanzas are sorted
/// by `Name:` like the real database.
pub fn format_selections(sels: &[Selection]) -> String {
    let mut sorted: Vec<&Selection> = sels.iter().collect();
    sorted.sort_by(|a, b| {
        format!("{}/{}", a.package, a.question).cmp(&format!("{}/{}", b.package, b.question))
    });
    let mut out = String::new();
    for s in sorted {
        out.push_str(&format!("Name: {}/{}\n", s.package, s.question));
        if !s.template.is_empty() {
            out.push_str(&format!("Template: {}\n", s.template));
        }
        if s.has_value {
            out.push_str(&format!("Value: {}\n", s.value));
        }
        if !s.owners.is_empty() {
            out.push_str(&format!("Owners: {}\n", s.owners));
        }
        if !s.flags.is_empty() {
            out.push_str(&format!("Flags: {}\n", s.flags));
        }
        if !s.variables.is_empty() {
            out.push_str("Variables:\n");
            for (k, v) in &s.variables {
                out.push_str(&format!(" {} = {}\n", k, v));
            }
        }
        out.push('\n');
    }
    out
}

/// Load the selections database from [`selections_path`].
pub fn load_selections() -> Result<Vec<Selection>, io::Error> {
    let path = selections_path();
    if path.exists() {
        let text = fs::read_to_string(&path)?;
        Ok(parse_selections(&text))
    } else {
        Ok(Vec::new())
    }
}

/// Keyed lookup: "package question" -> value. Returns `None` when the
/// question has no recorded value.
pub fn get_selection<'a>(sels: &'a [Selection], package: &str, question: &str) -> Option<&'a str> {
    sels.iter()
        .find(|s| s.package == package && s.question == question && s.has_value)
        .map(|s| s.value.as_str())
}

/// Upsert a selection value. `owners` defaults to the package name when
/// creating a new entry, matching debconf's single-owner convention.
pub fn set_selection(sels: &mut Vec<Selection>, package: &str, question: &str, value: &str) {
    if let Some(s) = sels
        .iter_mut()
        .find(|s| s.package == package && s.question == question)
    {
        s.value = value.to_string();
        s.has_value = true;
    } else {
        sels.push(Selection {
            package: package.to_string(),
            question: question.to_string(),
            template: format!("{package}/{question}"),
            value: value.to_string(),
            has_value: true,
            owners: package.to_string(),
            flags: String::new(),
            variables: Vec::new(),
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

/// A structured debconf template stanza, matching both the .templates
/// source format (`Template: pkg/question` header) and the compiled
/// templates.dat database (`Name: pkg/question` header).
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionTemplate {
    pub package: String,
    pub question: String,
    pub qtype: String,
    pub choices: Vec<String>,
    /// `Choices-C:` — the C locale variant of the choices list.
    pub choices_c: Vec<String>,
    pub default: String,
    /// `Description:` body (first line + continuation lines).
    pub description: String,
    /// `Extended_description:` — present only in templates.dat.
    pub extended_description: String,
    /// `Owners:` — template.dat only; the owning `pkg/question` keys.
    pub owners: String,
}

impl QuestionTemplate {
    /// Parse field lines of one template stanza body (everything after
    /// the stanza header, up to the blank-line separator). Localized
    /// variants (`Description-xx.UTF-8:` etc.) are skipped; `Choices-C:`
    /// and `Extended_description:`/`Owners:` (templates.dat) are kept.
    fn from_fields(pkg: &str, ques: &str, body: &str) -> Self {
        let mut qtype = String::new();
        let mut choices = Vec::new();
        let mut choices_c = Vec::new();
        let mut default = String::new();
        let mut description = String::new();
        let mut extended_description = String::new();
        let mut owners = String::new();
        let mut in_description = false;
        let mut in_extended = false;
        for line in body.lines() {
            if let Some(rest) = line.strip_prefix("Type:") {
                qtype = rest.trim().to_string();
                in_description = false;
                in_extended = false;
            } else if let Some(rest) = line.strip_prefix("Choices-C:") {
                choices_c = rest
                    .split(',')
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty())
                    .collect();
                in_description = false;
                in_extended = false;
            } else if let Some(rest) = line.strip_prefix("Choices:") {
                choices = rest
                    .split(',')
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty())
                    .collect();
                in_description = false;
                in_extended = false;
            } else if let Some(rest) = line.strip_prefix("Default:") {
                default = rest.trim().to_string();
                in_description = false;
                in_extended = false;
            } else if let Some(rest) = line.strip_prefix("Extended_description:") {
                extended_description = rest.trim().to_string();
                in_description = false;
                in_extended = true;
            } else if let Some(rest) = line.strip_prefix("Description:") {
                description = rest.trim().to_string();
                in_description = true;
                in_extended = false;
            } else if !line.starts_with(' ') && !line.starts_with('\t') && line.contains(':') {
                // any other "Field:" line (incl. localized variants)
                // ends the current multiline field
                in_description = false;
                in_extended = false;
                if let Some(rest) = line.strip_prefix("Owners:") {
                    owners = rest.trim().to_string();
                }
            } else if in_extended {
                let t = line.trim();
                if !t.is_empty() {
                    if !extended_description.is_empty() {
                        extended_description.push('\n');
                    }
                    extended_description.push_str(t);
                }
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
            choices_c,
            default,
            description,
            extended_description,
            owners,
        }
    }
}

/// Parse template text into structured [`QuestionTemplate`]s.
/// Accepts both stanza header forms: `Template: pkg/question`
/// (.templates source files) and `Name: pkg/question` (templates.dat).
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
        let header = line
            .strip_prefix("Template:")
            .or_else(|| line.strip_prefix("Name:"));
        if let Some(rest) = header {
            flush(&mut out, &pkg, &ques, &body, have_template);
            // real format: "pkg/question" in a single token
            let (p, q) = split_name(rest.trim());
            pkg = p;
            ques = q;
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

/// Parse .templates text into (package, question, template)
/// triples. Stanzas begin with `Template: pkg/question`.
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
            let (p, q) = split_name(rest.trim());
            pkg = p;
            ques = q;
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
    fn selections_parse_real_config_dat() {
        // Verbatim stanza shapes from /var/cache/debconf/config.dat.
        let text = "Name: foo/bar\nTemplate: foo/bar\nValue: qux\nOwners: foo\nFlags: seen\n\nName: a/b/c\nTemplate: a/b/c\nOwners: a\nVariables:\n enable_crts = x, y\n\n";
        let sels = parse_selections(text);
        assert_eq!(sels.len(), 2);
        assert_eq!(sels[0].package, "foo");
        assert_eq!(sels[0].question, "bar");
        assert_eq!(sels[0].template, "foo/bar");
        assert_eq!(sels[0].value, "qux");
        assert!(sels[0].has_value);
        assert_eq!(sels[0].flags, "seen");
        // unset value: no Value: line
        assert!(!sels[1].has_value);
        assert_eq!(
            sels[1].variables,
            vec![("enable_crts".to_string(), "x, y".to_string())]
        );
        let back = format_selections(&sels);
        let sels2 = parse_selections(&back);
        // format_selections sorts by Name: like the real database
        assert_eq!(sels2[0].package, "a");
        assert_eq!(sels2[1].package, "foo");
        assert_eq!(sels2[1], sels[0]);
        assert_eq!(sels2[0], sels[1]);
    }

    #[test]
    fn format_selections_sorted_and_real_fields() {
        let mut sels = Vec::new();
        set_selection(&mut sels, "z", "q", "v");
        set_selection(&mut sels, "a", "q", "w");
        let out = format_selections(&sels);
        // sorted by Name:, real field names, no '*'
        assert!(out.find("Name: a/q").unwrap() < out.find("Name: z/q").unwrap());
        assert!(out.contains("Template: a/q\n"));
        assert!(out.contains("Value: w\n"));
        assert!(!out.contains('*'));
    }

    #[test]
    fn set_get_selection() {
        let mut sels = Vec::new();
        set_selection(&mut sels, "p", "q/r", "v");
        assert_eq!(get_selection(&sels, "p", "q/r"), Some("v"));
        set_selection(&mut sels, "p", "q/r", "w");
        assert_eq!(get_selection(&sels, "p", "q/r"), Some("w"));
        assert_eq!(sels.len(), 1);
        // entry recorded against template name
        assert_eq!(sels[0].template, "p/q/r");
        assert_eq!(sels[0].owners, "p");
    }

    #[test]
    fn structured_templates_parse_real_templates_dat() {
        // Real templates.dat stanza shape (Name: header, Choices-C,
        // Extended_description, Owners, localized Description-* skipped).
        let t = "Name: foo/bar/baz\nType: select\nChoices: a, b, c\nChoices-C: a, b, c\nDefault: b\nDescription: pick one\nDescription-de.utf-8: übersetzt\nExtended_description: line one\\nline two\nOwners: foo/bar/baz\n\nName: foo/qux/quux\nType: boolean\nDescription: yes?\n";
        let v = parse_question_templates(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].package, "foo");
        assert_eq!(v[0].question, "bar/baz");
        assert_eq!(v[0].qtype, "select");
        assert_eq!(v[0].choices, vec!["a", "b", "c"]);
        assert_eq!(v[0].choices_c, vec!["a", "b", "c"]);
        assert_eq!(v[0].default, "b");
        assert_eq!(v[0].description, "pick one");
        assert_eq!(v[0].extended_description, "line one\\nline two");
        assert_eq!(v[0].owners, "foo/bar/baz");
        assert_eq!(v[1].qtype, "boolean");
        assert!(v[1].description.contains("yes?"));
    }

    #[test]
    fn templates_parse_dot_templates_source() {
        // Real .templates stanza header: "Template: pkg/question".
        let t = "Template: foo/bar/baz\nType: select\nChoices: a, b\nDescription: pick one\n continued\n\nTemplate: foo/qux/quux\nType: boolean\nDescription: yes?\n";
        let v = parse_templates(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "foo");
        assert_eq!(v[0].1, "bar/baz");
        assert!(v[0].2.contains("pick one"));
    }
}
