//! `tasks/command-detector.ts`: slash commands and the few phrases that are commands, without
//! a model call.

use sb_contracts::tasks::types::{ClassificationResult, ParsedCommand, TaskCommand, TaskRequest};
use sb_js::JsString;
use sb_js::jsre::RegExp;

use crate::text;

const PREFIX_COMMANDS: &[(&str, TaskCommand)] = &[
    ("/status", TaskCommand::Status),
    ("/cancel", TaskCommand::Cancel),
    ("/tasks", TaskCommand::Tasks),
    ("/detail", TaskCommand::Detail),
    ("/help", TaskCommand::Help),
    ("/pause", TaskCommand::Pause),
    ("/resume", TaskCommand::Resume),
    ("/model", TaskCommand::Model),
    ("/iptal", TaskCommand::Cancel),
    ("/durum", TaskCommand::Status),
    ("/gorevler", TaskCommand::Tasks),
    ("/detay", TaskCommand::Detail),
    ("/yardim", TaskCommand::Help),
    ("/duraklat", TaskCommand::Pause),
    ("/devam", TaskCommand::Resume),
    ("/goal", TaskCommand::Goal),
    ("/hedef", TaskCommand::Goal),
    ("/autonomous", TaskCommand::Autonomous),
    ("/autonomy", TaskCommand::Autonomous),
    ("/otonom", TaskCommand::Autonomous),
    ("/otonomi", TaskCommand::Autonomous),
    ("/persona", TaskCommand::Persona),
    ("/kisilik", TaskCommand::Persona),
    ("/daemon", TaskCommand::Daemon),
    ("/arka-plan", TaskCommand::Daemon),
    ("/agent", TaskCommand::Agent),
    ("/ajan", TaskCommand::Agent),
    ("/routing", TaskCommand::Routing),
    ("/yonlendirme", TaskCommand::Routing),
    ("/token", TaskCommand::Token),
    ("/budget", TaskCommand::Token),
    ("/butce", TaskCommand::Token),
    ("/bütçe", TaskCommand::Token),
    ("/retry", TaskCommand::Retry),
    ("/dene", TaskCommand::Retry),
    ("/continue", TaskCommand::Continue),
    ("/surdur", TaskCommand::Continue),
    ("/sürdür", TaskCommand::Continue),
    ("/vault", TaskCommand::Vault),
    ("/campaign", TaskCommand::Campaign),
    ("/kampanya", TaskCommand::Campaign),
    ("/build", TaskCommand::Campaign),
    ("/insa", TaskCommand::Campaign),
    ("/inşa", TaskCommand::Campaign),
    ("/measure", TaskCommand::Measure),
    ("/olc", TaskCommand::Measure),
    ("/ölç", TaskCommand::Measure),
    ("/guardian", TaskCommand::Guardian),
    ("/bekci", TaskCommand::Guardian),
    ("/bekçi", TaskCommand::Guardian),
    ("/run", TaskCommand::Run),
    ("/calistir", TaskCommand::Run),
    ("/çalıştır", TaskCommand::Run),
];

/// The names a lower-cased first word finds on the original's plain object without being one of
/// its commands.
const OBJECT_MEMBERS: &[&str] = &["constructor", "__proto__"];

/// What `detectCommand` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detection {
    Classified(ClassificationResult),
    /// `{ type: "command" }` whose `command` is not a command name: what the original's object
    /// holds under `constructor` (a function) or `__proto__` (an object).
    ObjectMember {
        member: &'static str,
        args: Vec<String>,
    },
}

/// A keyword rule: a pattern's source, its flags and the command it names.
struct Keyword {
    source: String,
    flags: &'static str,
    command: TaskCommand,
}

const POLITE: &str = r"right\s+now|now|please|pls|lütfen|hemen|şimdi";

/// What a stop may add without meaning something else: words pointing back at the task, and
/// thanks.
const ABOUT_THE_TASK: &[&str] = &[
    "bunu",
    "[şs]unu",
    "onu",
    r"(?:(?:[şs]u|bu|o)\s+)?(?:g[öo]revi|i[şs]i)",
    "it",
    r"this(?:\s+task)?",
    r"that(?:\s+task)?",
    r"the(?:\s+current)?\s+task",
    "thanks",
    r"thank\s+you",
    "te[şs]ekkürler",
    "art[ıi]k",
    r"for\s+now",
    "[şs]imdilik",
];

/// A phrase that stops or restarts work is the command only when it is the whole message.
fn action(phrase: &str, about_the_task: bool, command: TaskCommand) -> Keyword {
    let allowed = if about_the_task {
        format!("{POLITE}|{}", ABOUT_THE_TASK.join("|"))
    } else {
        POLITE.to_owned()
    };
    let words = format!(r"(?:[\s,.!]+(?:{allowed}))*");
    Keyword {
        source: format!(r"^(?:{phrase}){words}(?:[\s,.!]+(?<taskId>task_[\w-]+){words})?\s*[.!]*$"),
        flags: "iu",
        command,
    }
}

/// English "cancel"/"pause" alone is a word of too many requests: it needs what it stops.
fn english(verb: &str) -> String {
    format!(
        r"{verb}(?:\s+(?:task|it))?(?=\s+task_)|{verb}\s+(?:task|it|this(?:\s+task)?|that(?:\s+task)?|the(?:\s+current)?\s+task)"
    )
}

fn leading(source: &str, command: TaskCommand) -> Keyword {
    Keyword {
        source: source.to_owned(),
        flags: "i",
        command,
    }
}

fn keywords() -> Vec<Keyword> {
    use TaskCommand::{Cancel, Pause, Resume, Status, Tasks};
    vec![
        action(r"[iİ]ptal\s+et", true, Cancel),
        action(&english("cancel"), true, Cancel),
        leading(r"^durumu?\s+ne", Status),
        leading(r"^(ne\s+)?durumdas?[ıi]?n?", Status),
        leading(r"^task\s+status", Status),
        leading(r"^what('s| is) the status", Status),
        leading(r"^görevleri?(mi?)?\s+(göster|listele)", Tasks),
        leading(r"^(show|list)\s+(my\s+)?tasks", Tasks),
        action("duraklat", true, Pause),
        action(&english("pause"), true, Pause),
        action(r"devam\s+et", false, Resume),
        action(
            r"resume(?:\s+(?:task|it))?(?=\s+task_)|resume\s+(?:task|it)",
            false,
            Resume,
        ),
    ]
}

thread_local! {
    static KEYWORDS: std::cell::RefCell<Vec<(RegExp, TaskCommand)>> = std::cell::RefCell::new(
        keywords()
            .into_iter()
            // The tests of every rule rule out a refusal.
            .filter_map(|k| Some((RegExp::from_str(&k.source, k.flags).ok()?, k.command)))
            .collect(),
    );
}

fn strings(words: impl Iterator<Item = JsString>) -> Vec<String> {
    words.map(|w| w.to_string_lossy()).collect()
}

pub fn detect_command(input: &JsString) -> Detection {
    let trimmed = text::trimmed(input);
    let words = text::split_spaces(trimmed.units());

    // 1. Prefix commands.
    let first_word = words
        .first()
        .map(|w| sb_js::to_lower_case(&w.to_string_lossy()))
        .unwrap_or_default();
    let args = || strings(words.iter().skip(1).cloned());
    if let Some(&(_, command)) = PREFIX_COMMANDS.iter().find(|(p, _)| *p == first_word) {
        return command_result(command, args());
    }
    if let Some(&member) = OBJECT_MEMBERS.iter().find(|m| **m == first_word) {
        return Detection::ObjectMember {
            member,
            args: args(),
        };
    }

    // 2. Keyword patterns.
    let units = trimmed.units();
    let found = KEYWORDS.with_borrow_mut(|rules| {
        rules.iter_mut().find_map(|(re, command)| {
            let found = re.exec(units)?;
            let whole = found.as_slice(units).len();
            let task_id: Vec<u16> = "taskId".encode_utf16().collect();
            let rest = found
                .named_group(units, &task_id)
                .unwrap_or_else(|| units.get(whole..).unwrap_or_default());
            Some((*command, sb_js::trim_units(rest).to_vec()))
        })
    });
    if let Some((command, after)) = found {
        let args = if after.is_empty() {
            Vec::new()
        } else {
            strings(text::split_spaces(&after).into_iter())
        };
        return command_result(command, args);
    }

    // 3. Default: a task request.
    Detection::Classified(ClassificationResult::TaskRequest(TaskRequest {
        prompt: trimmed,
    }))
}

fn command_result(command: TaskCommand, args: Vec<String>) -> Detection {
    Detection::Classified(ClassificationResult::Command(ParsedCommand {
        command,
        args,
    }))
}
