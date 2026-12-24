//! Command-line parsing: a table of commands, options anywhere after them, and help made from the
//! same table.

use std::{collections::HashMap, fmt::Write};

pub struct Command {
    /// `"periodic add"`
    pub path: &'static str,
    /// `"<id>"`, `"<title...>"`
    pub args: &'static str,
    pub about: &'static str,
    /// Flags as help shows them, and what they do.
    pub options: &'static [&'static [Flag]],
    pub hidden: bool,
}
pub type Flag = (&'static str, &'static str);

#[derive(Default, Debug)]
pub struct Parsed {
    pub command: &'static str,
    pub args: Vec<String>,
    pub json: bool,
    pub home: Option<String>,
    values: HashMap<&'static str, Vec<String>>,
}
impl Parsed {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).and_then(|values| values.last()).map(String::as_str)
    }
    pub fn all(&self, name: &str) -> &[String] {
        self.values.get(name).map_or(&[], Vec::as_slice)
    }
    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }
    pub fn arg(&self, index: usize) -> &str {
        self.args.get(index).map_or("", String::as_str)
    }
}

#[derive(Debug)]
pub enum Stop {
    /// Print this and succeed.
    Say(String),
    /// Print this to stderr and fail.
    Fail(String),
}

const GLOBAL: &[Flag] =
    &[("--json", "machine-readable JSON output"), ("--home <dir>", "TodoCue home (default ~/.todocue or $TODOCUE_HOME)")];
const HELP: Flag = ("-h, --help", "display help for command");

struct Spec {
    long: &'static str,
    short: Option<char>,
    value: bool,
    display: &'static str,
}
fn spec(display: &'static str) -> Spec {
    let flags = display.split(" <").next().unwrap_or(display);
    let long = flags.split(", ").last().unwrap_or(flags).trim_start_matches("--");
    let short = flags.strip_prefix('-').and_then(|rest| rest.chars().next()).filter(|c| *c != '-');
    Spec { long, short, value: display.contains(" <"), display }
}

pub struct Program {
    pub about: &'static str,
    pub version: &'static str,
    /// Groups such as `periodic`, and what they are about.
    pub groups: &'static [(&'static str, &'static str)],
    pub commands: &'static [Command],
    /// Second names: `("ls", "list")`.
    pub aliases: &'static [(&'static str, &'static str)],
}

impl Program {
    pub fn parse(&self, input: &[String]) -> Result<Parsed, Stop> {
        let mut parsed = Parsed::default();
        let mut words = input.iter();
        // Everything before the command can only be a global option.
        let mut path = String::new();
        let command = loop {
            let Some(word) = words.next() else {
                return Err(if path.is_empty() { Stop::Fail(self.help_program()) } else { Stop::Fail(self.help_group(&path)) });
            };
            match word.as_str() {
                "-V" | "--version" if path.is_empty() => return Err(Stop::Say(self.version.into())),
                "-h" | "--help" => return Err(Stop::Say(self.help(&path))),
                "help" => {
                    let rest: Vec<&str> = path.split(' ').filter(|p| !p.is_empty()).chain(words.map(String::as_str)).collect();
                    return Err(Stop::Say(self.help(&rest.join(" "))));
                }
                "--json" => parsed.json = true,
                "--home" => match words.next() {
                    Some(home) => parsed.home = Some(home.clone()),
                    None => return Err(Stop::Fail("error: option '--home <dir>' argument missing\n".into())),
                },
                _ if word.starts_with("--home=") => parsed.home = Some(word["--home=".len()..].into()),
                _ if word.starts_with('-') && word.len() > 1 => {
                    return Err(Stop::Fail(format!("error: unknown option '{word}'\n\n{}", self.help(&path))))
                }
                _ => {
                    let name = self.aliases.iter().find(|(alias, _)| path.is_empty() && alias == word).map_or(word.as_str(), |(_, name)| name);
                    let full = if path.is_empty() { name.to_string() } else { format!("{path} {name}") };
                    if let Some(command) = self.commands.iter().find(|command| command.path == full) {
                        break command;
                    }
                    if !path.is_empty() || !self.groups.iter().any(|(group, _)| *group == full) {
                        return Err(Stop::Fail(format!("error: unknown command '{word}'\n\n{}", self.help(&path))));
                    }
                    path = full;
                }
            }
        };
        parsed.command = command.path;
        let fail = |message: String| Stop::Fail(format!("error: {message}\n\n{}", self.help_command(command)));
        let specs: Vec<Spec> = command.options.iter().copied().flatten().chain(GLOBAL).map(|(display, _)| spec(display)).collect();
        let mut only_args = false;
        while let Some(word) = words.next() {
            if only_args || !word.starts_with('-') || word == "-" {
                parsed.args.push(word.clone());
                continue;
            }
            if word == "--" {
                only_args = true;
                continue;
            }
            if word == "-h" || word == "--help" {
                return Err(Stop::Say(self.help_command(command)));
            }
            // `--name`, `--name=value`, `-n value` or `-nvalue`.
            let (found, attached) = if let Some(long) = word.strip_prefix("--") {
                let (name, value) = long.split_once('=').map_or((long, None), |(name, value)| (name, Some(value.to_string())));
                (specs.iter().find(|spec| spec.long == name), value)
            } else {
                let mut letters = word[1..].chars();
                let letter = letters.next();
                let rest = letters.as_str();
                (specs.iter().find(|spec| spec.short == letter), (!rest.is_empty()).then(|| rest.to_string()))
            };
            let Some(spec) = found else { return Err(fail(format!("unknown option '{word}'"))) };
            let value = match (spec.value, attached) {
                (false, None) => String::new(),
                (false, Some(_)) => return Err(fail(format!("unknown option '{word}'"))),
                (true, Some(value)) => value,
                (true, None) => match words.next() {
                    Some(value) => value.clone(),
                    None => return Err(fail(format!("option '{}' argument missing", spec.display))),
                },
            };
            match spec.long {
                "json" => parsed.json = true,
                "home" => parsed.home = Some(value),
                long => parsed.values.entry(long).or_default().push(value),
            }
        }
        let wanted: Vec<&str> = command.args.split(' ').filter(|arg| !arg.is_empty()).collect();
        if let Some(missing) = wanted.get(parsed.args.len()) {
            let name = missing.trim_matches(['<', '>']).trim_end_matches("...");
            return Err(fail(format!("missing required argument '{name}'")));
        }
        if parsed.args.len() > wanted.len() && !wanted.last().is_some_and(|arg| arg.ends_with("...>")) {
            let (many, count) = (if wanted.len() == 1 { "" } else { "s" }, wanted.len());
            let name = command.path.rsplit(' ').next().unwrap_or_default();
            return Err(fail(format!(
                "too many arguments for '{name}'. Expected {count} argument{many} but got {}.",
                parsed.args.len()
            )));
        }
        Ok(parsed)
    }

    // ---- help ----------------------------------------------------------------------------------

    fn help(&self, path: &str) -> String {
        if let Some(command) = self.commands.iter().find(|command| command.path == path) {
            return self.help_command(command);
        }
        if self.groups.iter().any(|(group, _)| *group == path) { self.help_group(path) } else { self.help_program() }
    }
    /// `list|ls`
    fn spelled(&self, path: &str) -> String {
        let alias = self.aliases.iter().find(|(_, name)| *name == path);
        alias.map_or(path.into(), |(alias, _)| format!("{path}|{alias}"))
    }
    fn term(command: &Command, name: &str) -> String {
        let options = if command.options.iter().any(|flags| !flags.is_empty()) { " [options]" } else { "" };
        format!("{name}{options}{}{}", if command.args.is_empty() { "" } else { " " }, command.args)
    }
    fn help_program(&self) -> String {
        let mut rows: Vec<(String, &str)> = Vec::new();
        for command in self.commands.iter().filter(|command| !command.hidden) {
            let (first, nested) = command.path.split_once(' ').map_or((command.path, false), |(group, _)| (group, true));
            if nested {
                let about = self.groups.iter().find(|(group, _)| *group == first).map_or("", |(_, about)| about);
                if !rows.iter().any(|(term, _)| term == first) {
                    rows.push((first.into(), about));
                }
                continue;
            }
            rows.push((Self::term(command, &self.spelled(first)), command.about));
        }
        rows.push(("help [command]".into(), HELP.1));
        let options: Vec<Flag> = [("-V, --version", "output the version number")].into_iter().chain(GLOBAL.iter().copied()).collect();
        page("todocue [options] [command]", self.about, &options, &rows)
    }
    fn help_group(&self, path: &str) -> String {
        let about = self.groups.iter().find(|(group, _)| *group == path).map_or("", |(_, about)| about);
        let inside = self.commands.iter().filter_map(|command| Some((command, command.path.strip_prefix(path)?.strip_prefix(' ')?)));
        let mut rows: Vec<(String, &str)> = inside.map(|(command, name)| (Self::term(command, name), command.about)).collect();
        rows.push(("help [command]".into(), HELP.1));
        page(&format!("todocue {path} [options] [command]"), about, &[], &rows)
    }
    fn help_command(&self, command: &Command) -> String {
        let options: Vec<Flag> = command.options.iter().copied().flatten().copied().collect();
        let args = if command.args.is_empty() { String::new() } else { format!(" {}", command.args) };
        page(&format!("todocue {} [options]{args}", self.spelled(command.path)), command.about, &options, &[])
    }
}

fn page(usage: &str, about: &str, options: &[Flag], commands: &[(String, &str)]) -> String {
    let options: Vec<(String, &str)> =
        options.iter().chain([&HELP]).map(|(term, about)| (term.to_string(), *about)).collect();
    let column = options.iter().chain(commands).map(|(term, _)| term.chars().count()).max().unwrap_or(0) + 2;
    let mut out = format!("Usage: {usage}\n");
    if !about.is_empty() {
        let _ = write!(out, "\n{}\n", wrap(about, 80).join("\n"));
    }
    for (title, rows) in [("Options", options.as_slice()), ("Commands", commands)] {
        if rows.is_empty() {
            continue;
        }
        let _ = write!(out, "\n{title}:\n");
        for (term, about) in rows {
            let lines = wrap(about, 80 - column - 2);
            let _ = write!(out, "  {term:column$}{}", lines.first().map_or("", String::as_str));
            out.truncate(out.trim_end().len());
            for line in lines.iter().skip(1) {
                let _ = write!(out, "\n{:indent$}{line}", "", indent = column + 2);
            }
            out.push('\n');
        }
    }
    out
}
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let line = lines.last_mut().expect("a line");
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(word.into());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines
}
