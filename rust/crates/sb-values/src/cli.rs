//! The part of commander 12 the ported commands use: subcommands, long options with and
//! without a value (with a shown default, or required), positional arguments, `help`, and its
//! error and help text. Positional options are on, as `src/index.ts` has them, and excess
//! arguments are allowed, commander 12's default.
//!
//! What is missing and needs adding with the first command that uses it: short flags, variadic
//! arguments, aliases.

use sb_js::{Regex, len16, locale_compare, slice16};

#[derive(Debug)]
pub struct Command {
    pub name: &'static str,
    pub description: &'static str,
    pub arguments: &'static [Argument],
    /// The command's own options; `-h, --help` is every command's and is not listed.
    pub options: &'static [Flag],
    /// A command with subcommands has no action of its own; one without has.
    pub commands: &'static [Command],
}

#[derive(Debug)]
pub struct Argument {
    pub name: &'static str,
    pub required: bool,
}

/// A `--long` option.
#[derive(Debug)]
pub struct Flag {
    pub long: &'static str,
    pub description: &'static str,
    /// The value it takes; `None` is a boolean option.
    pub value: Option<OptionValue>,
}

/// What `--long <placeholder>` takes.
#[derive(Debug)]
pub struct OptionValue {
    /// `<n>`, as the option's definition writes it.
    pub placeholder: &'static str,
    /// The default commander shows in help. The command applies it itself.
    pub default: Option<&'static str>,
    /// `.requiredOption`.
    pub mandatory: bool,
}

/// `process.stdout.columns` and `process.stderr.columns`, `None` when not a terminal.
#[derive(Clone, Copy, Debug, Default)]
pub struct Widths {
    pub stdout: Option<u16>,
    pub stderr: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub enum Outcome {
    /// An action is to run.
    Action {
        command: &'static str,
        arguments: Vec<String>,
        flags: Vec<&'static str>,
        /// The options that took a value; the last one given wins.
        values: Vec<(&'static str, String)>,
        /// The names from the program down to the command.
        path: Vec<String>,
    },
    /// Help or an error: write `text` to `stream` and leave with `code`.
    Exit {
        stream: Stream,
        text: String,
        code: u8,
    },
}

const HELP_FLAGS: &str = "-h, --help";
const HELP_DESCRIPTION: &str = "display help for command";

/// `command._parseCommand([], argv)`, where `parents` are the names above it.
pub fn dispatch(
    parents: &[&str],
    command: &'static Command,
    argv: &[String],
    widths: Widths,
) -> Outcome {
    let parser = Parser { widths };
    parser.parse(&mut parents.to_vec(), command, Vec::new(), argv)
}

struct Parser {
    widths: Widths,
}

#[derive(Default)]
struct Parsed {
    operands: Vec<String>,
    unknown: Vec<String>,
    flags: Vec<&'static str>,
    values: Vec<(&'static str, String)>,
}

/// `command.options` term, `--limit <n>`.
fn option_term(flag: &Flag) -> String {
    match &flag.value {
        Some(value) => format!("{} {}", flag.long, value.placeholder),
        None => flag.long.to_owned(),
    }
}

fn set_value(values: &mut Vec<(&'static str, String)>, long: &'static str, value: String) {
    match values.iter_mut().find(|(name, _)| *name == long) {
        Some(found) => found.1 = value,
        None => values.push((long, value)),
    }
}

fn find<'a>(command: &'a Command, name: &str) -> Option<&'a Command> {
    command.commands.iter().find(|c| c.name == name)
}

/// The implicit `help [command]`.
fn has_help_command(command: &Command) -> bool {
    !command.commands.is_empty()
}

fn is_help_flag(arg: &str) -> bool {
    arg == "-h" || arg == "--help"
}

fn parse_options(command: &Command, argv: &[String]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut to_unknown = false;
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            if to_unknown {
                parsed.unknown.push(arg.clone());
                parsed.unknown.extend(args.cloned());
            } else {
                parsed.operands.extend(args.cloned());
            }
            break;
        }
        let maybe_option = arg != "-" && arg.starts_with('-');
        if maybe_option {
            if let Some(flag) = command.options.iter().find(|f| f.long == arg) {
                if flag.value.is_some() {
                    let Some(value) = args.next() else {
                        return Err(format!(
                            "error: option '{}' argument missing",
                            option_term(flag)
                        ));
                    };
                    set_value(&mut parsed.values, flag.long, value.clone());
                } else {
                    parsed.flags.push(flag.long);
                }
                continue;
            }
            // `--long=value`.
            if let Some((name, value)) = arg.split_once('=')
                && len16(name) > 2
                && name.starts_with("--")
                && let Some(flag) = command
                    .options
                    .iter()
                    .find(|f| f.long == name && f.value.is_some())
            {
                set_value(&mut parsed.values, flag.long, value.to_owned());
                continue;
            }
            to_unknown = true;
        }
        if parsed.operands.is_empty() && parsed.unknown.is_empty() {
            if find(command, arg).is_some() {
                parsed.operands.push(arg.clone());
                parsed.unknown.extend(args.cloned());
                break;
            }
            if has_help_command(command) && arg == "help" {
                parsed.operands.push(arg.clone());
                parsed.operands.extend(args.cloned());
                break;
            }
        }
        if to_unknown {
            parsed.unknown.push(arg.clone());
        } else {
            parsed.operands.push(arg.clone());
        }
    }
    Ok(parsed)
}

fn error(message: String) -> Outcome {
    Outcome::Exit {
        stream: Stream::Stderr,
        text: format!("{message}\n"),
        code: 1,
    }
}

impl Parser {
    fn help(&self, parents: &[&str], command: &Command, as_error: bool) -> Outcome {
        let (stream, columns, code) = if as_error {
            (Stream::Stderr, self.widths.stderr, 1)
        } else {
            (Stream::Stdout, self.widths.stdout, 0)
        };
        let width = columns.filter(|&w| w > 0).map_or(80, usize::from);
        Outcome::Exit {
            stream,
            text: format_help(parents, command, width),
            code,
        }
    }

    fn parse(
        &self,
        parents: &mut Vec<&str>,
        command: &'static Command,
        mut operands: Vec<String>,
        unknown: &[String],
    ) -> Outcome {
        let parsed = match parse_options(command, unknown) {
            Ok(parsed) => parsed,
            Err(message) => return error(message),
        };
        operands.extend(parsed.operands);
        let unknown = parsed.unknown;

        if let Some(first) = operands.first()
            && let Some(sub) = find(command, first)
        {
            parents.push(command.name);
            let rest = operands.get(1..).unwrap_or_default().to_vec();
            return self.parse(parents, sub, rest, &unknown);
        }
        if has_help_command(command) && operands.first().is_some_and(|o| o == "help") {
            return self.help_command(parents, command, operands.get(1));
        }
        let args: Vec<String> = operands.iter().chain(&unknown).cloned().collect();
        let has_action = command.commands.is_empty();
        if !has_action && args.is_empty() {
            return self.help(parents, command, true);
        }
        if unknown.iter().any(|a| is_help_flag(a)) {
            return self.help(parents, command, false);
        }
        if !has_action && !operands.is_empty() {
            return error(unknown_command(command, &args));
        }
        if let Some(flag) = command.options.iter().find(|f| {
            f.value.as_ref().is_some_and(|v| v.mandatory)
                && !parsed.values.iter().any(|(name, _)| *name == f.long)
        }) && has_action
        {
            return error(format!(
                "error: required option '{}' not specified",
                option_term(flag)
            ));
        }
        if let Some(flag) = unknown.first() {
            return error(unknown_option(command, flag));
        }
        if !has_action {
            return self.help(parents, command, true);
        }
        if let Some((_, missing)) = command
            .arguments
            .iter()
            .enumerate()
            .find(|(i, a)| a.required && *i >= args.len())
        {
            return error(format!(
                "error: missing required argument '{}'",
                missing.name
            ));
        }
        Outcome::Action {
            command: command.name,
            arguments: args,
            flags: parsed.flags,
            values: parsed.values,
            path: parents
                .iter()
                .chain([&command.name])
                .map(|name| (*name).to_owned())
                .collect(),
        }
    }

    fn help_command(
        &self,
        parents: &mut Vec<&str>,
        command: &'static Command,
        name: Option<&String>,
    ) -> Outcome {
        let Some(name) = name.filter(|n| !n.is_empty()) else {
            return self.help(parents, command, false);
        };
        match find(command, name) {
            Some(sub) => {
                parents.push(command.name);
                self.help(parents, sub, false)
            }
            // `_dispatchSubcommand` of a name that is no command.
            None => self.help(parents, command, true),
        }
    }
}

fn unknown_command(command: &Command, args: &[String]) -> String {
    let name = args.first().map_or("", String::as_str);
    let mut candidates: Vec<&str> = command.commands.iter().map(|c| c.name).collect();
    candidates.push("help");
    format!(
        "error: unknown command '{name}'{}",
        suggest_similar(name, &candidates)
    )
}

fn unknown_option(command: &Command, flag: &str) -> String {
    let suggestion = if flag.starts_with("--") {
        let mut candidates: Vec<&str> = command.options.iter().map(|f| f.long).collect();
        candidates.push("--help");
        suggest_similar(flag, &candidates)
    } else {
        String::new()
    };
    format!("error: unknown option '{flag}'{suggestion}")
}

const MAX_DISTANCE: usize = 3;

/// Optimal string alignment distance over UTF-16 units, as `suggestSimilar.js` has it.
fn edit_distance(a: &[u16], b: &[u16]) -> usize {
    if a.len().abs_diff(b.len()) > MAX_DISTANCE {
        return a.len().max(b.len());
    }
    let mut rows: Vec<Vec<usize>> = vec![(0..=b.len()).collect()];
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a.get(i - 1) != b.get(j - 1));
            let above = rows.get(i - 1);
            let deletion = above.and_then(|r| r.get(j)).map_or(usize::MAX, |d| d + 1);
            let insertion = row.get(j - 1).map_or(usize::MAX, |d| d + 1);
            let substitution = above
                .and_then(|r| r.get(j - 1))
                .map_or(usize::MAX, |d| d + cost);
            let mut best = deletion.min(insertion).min(substitution);
            if i > 1
                && j > 1
                && a.get(i - 1) == b.get(j - 2)
                && a.get(i - 2) == b.get(j - 1)
                && let Some(swapped) = rows.get(i - 2).and_then(|r| r.get(j - 2))
            {
                best = best.min(swapped + 1);
            }
            row.push(best);
        }
        rows.push(row);
    }
    rows.last()
        .and_then(|r| r.last())
        .copied()
        .unwrap_or_default()
}

/// `suggestSimilar(word, candidates)`.
pub fn suggest_similar(word: &str, candidates: &[&str]) -> String {
    let options = word.starts_with("--");
    let bare =
        |s: &str| -> Vec<u16> { s.encode_utf16().skip(if options { 2 } else { 0 }).collect() };
    let target = bare(word);
    let mut similar: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut best = MAX_DISTANCE;
    for &candidate in candidates {
        if seen.contains(&candidate) {
            continue;
        }
        seen.push(candidate);
        let units = bare(candidate);
        if units.len() <= 1 {
            continue;
        }
        let distance = edit_distance(&target, &units);
        let length = target.len().max(units.len());
        let similarity = (length as f64 - distance as f64) / length as f64;
        if similarity > 0.4 {
            let name = String::from_utf16_lossy(&units);
            if distance < best {
                best = distance;
                similar = vec![name];
            } else if distance == best {
                similar.push(name);
            }
        }
    }
    sb_js::sort_by(&mut similar, |a, b| locale_compare(a, b) as i32 as f64);
    if options {
        for name in &mut similar {
            name.insert_str(0, "--");
        }
    }
    match similar.as_slice() {
        [] => String::new(),
        [one] => format!("\n(Did you mean {one}?)"),
        many => format!("\n(Did you mean one of {}?)", many.join(", ")),
    }
}

/// `text.padEnd(width)`.
pub fn pad_end(text: &str, width: usize) -> String {
    let fill = width.saturating_sub(len16(text));
    format!("{text}{}", " ".repeat(fill))
}

fn argument_term(argument: &Argument) -> String {
    if argument.required {
        format!("<{}>", argument.name)
    } else {
        format!("[{}]", argument.name)
    }
}

fn subcommand_term(command: &Command) -> String {
    let mut term = command.name.to_owned();
    if !command.options.is_empty() {
        term.push_str(" [options]");
    }
    for argument in command.arguments {
        term.push(' ');
        term.push_str(&argument_term(argument));
    }
    term
}

/// `Help.optionDescription`: a default is a string, shown as `JSON.stringify` writes it.
fn option_description(flag: &Flag) -> String {
    match flag.value.as_ref().and_then(|v| v.default) {
        Some(default) => format!("{} (default: \"{default}\")", flag.description),
        None => flag.description.to_owned(),
    }
}

/// `Help.formatHelp` for a program that has subcommands and an action of its own, which
/// therefore has no `help [command]`.
pub fn action_program_help(command: &Command, width: usize) -> String {
    format_with(&[], command, width, false)
}

/// `Help.formatHelp`.
fn format_help(parents: &[&str], command: &Command, width: usize) -> String {
    format_with(parents, command, width, has_help_command(command))
}

fn format_with(parents: &[&str], command: &Command, width: usize, help_command: bool) -> String {
    let mut options: Vec<(String, String)> = command
        .options
        .iter()
        .map(|f| (option_term(f), option_description(f)))
        .collect();
    options.push((HELP_FLAGS.to_owned(), HELP_DESCRIPTION.to_owned()));
    let mut commands: Vec<(String, String)> = command
        .commands
        .iter()
        .map(|c| (subcommand_term(c), c.description.to_owned()))
        .collect();
    if help_command {
        commands.push(("help [command]".to_owned(), HELP_DESCRIPTION.to_owned()));
    }
    let term_width = options
        .iter()
        .chain(&commands)
        .map(|(term, _)| len16(term))
        .max()
        .unwrap_or_default();

    let list = |items: &[(String, String)]| -> String {
        let lines: Vec<String> = items
            .iter()
            .map(|(term, description)| {
                let full = format!("{}{description}", pad_end(term, term_width + 2));
                wrap(&full, width.saturating_sub(2), term_width + 2)
            })
            .collect();
        format!("  {}", lines.join("\n").replace('\n', "\n  "))
    };

    let mut usage: Vec<String> = parents.iter().map(|p| (*p).to_owned()).collect();
    usage.push(command.name.to_owned());
    usage.push("[options]".to_owned());
    if !command.commands.is_empty() {
        usage.push("[command]".to_owned());
    }
    usage.extend(command.arguments.iter().map(argument_term));

    let mut out = vec![format!("Usage: {}", usage.join(" ")), String::new()];
    if !command.description.is_empty() {
        out.push(wrap(command.description, width, 0));
        out.push(String::new());
    }
    out.extend(["Options:".to_owned(), list(&options), String::new()]);
    if !commands.is_empty() {
        out.extend(["Commands:".to_owned(), list(&commands), String::new()]);
    }
    out.join("\n")
}

/// `Help.wrap(str, width, indent)` for text with no line breaks of its own, which all of the
/// ported commands' descriptions are.
fn wrap(text: &str, width: usize, indent: usize) -> String {
    const MIN_COLUMN_WIDTH: usize = 40;
    let Some(column) = width.checked_sub(indent).filter(|&c| c >= MIN_COLUMN_WIDTH) else {
        return text.to_owned();
    };
    let source = format!(
        "\n|.{{1,{}}}([\\s\u{200B}]|$)|[^\\s\u{200B}]+?([\\s\u{200B}]|$)",
        column - 1
    );
    let leading = slice16(text, 0, Some(indent as i64));
    let body = slice16(text, indent as i64, None);
    // The pattern is fixed but for a number, so it compiles and `match_all` has its flag.
    let Ok(lines) = Regex::new(&source, "g").and_then(|re| re.match_all(&body)) else {
        return text.to_owned();
    };
    let indentation = " ".repeat(indent);
    let wrapped: Vec<String> = lines
        .into_iter()
        .enumerate()
        .map(|(i, found)| {
            let line = found
                .groups
                .into_iter()
                .next()
                .flatten()
                .unwrap_or_default();
            if line == "\n" {
                return String::new();
            }
            let line = sb_js::trim_end(&line);
            if i > 0 {
                format!("{indentation}{line}")
            } else {
                line.to_owned()
            }
        })
        .collect();
    format!("{leading}{}", wrapped.join("\n"))
}
