//! `config/preset-cli.ts`: `preset list | show <name> | set <name> | models [provider]`.

use std::io::Write;

use sb_js::json::{self, Object, Value};
use sb_js::number::number_to_string;
use sb_values::cli::{self, Argument, Command, Flag, Outcome, Stream, Widths, pad_end};

use crate::env_file::{PersistSetupOptions, persist_setup};
use crate::presets::{ModelOption, PROVIDER_MODEL_OPTIONS, SystemPreset, get_preset, list_presets};

const JSON: &[Flag] = &[Flag {
    value: None,
    long: "--json",
    description: "Output as JSON",
}];
const NAME: &[Argument] = &[Argument {
    name: "name",
    required: true,
}];

pub static PRESET_COMMAND: Command = Command {
    name: "preset",
    description: "Manage system presets for provider/model configuration",
    arguments: &[],
    options: &[],
    commands: &[
        Command {
            name: "list",
            description: "List all available presets",
            arguments: &[],
            options: JSON,
            commands: &[],
        },
        Command {
            name: "show",
            description: "Show detailed configuration for a preset",
            arguments: NAME,
            options: JSON,
            commands: &[],
        },
        Command {
            name: "set",
            description: "Set the active system preset (writes to .env)",
            arguments: NAME,
            options: &[],
            commands: &[],
        },
        Command {
            name: "models",
            description: "Show available models for a provider (or all providers)",
            arguments: &[Argument {
                name: "provider",
                required: false,
            }],
            options: JSON,
            commands: &[],
        },
    ],
};

/// `console.log` and `console.error`: neither reports a failed write to its caller.
///
/// A writer may keep what its stream has no room for; `flush` waits until that is written. It is
/// called only where the original's process runs to its end by itself.
pub struct Console<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    /// Why standard output stopped taking lines, in the words of the writer.
    lost: Option<String>,
}

impl<'a> Console<'a> {
    pub fn new(out: &'a mut dyn Write, err: &'a mut dyn Write) -> Self {
        Self {
            out,
            err,
            lost: None,
        }
    }

    pub fn log(&mut self, line: &str) {
        // A stream that failed takes nothing more.
        if self.lost.is_none() {
            let written = self.out.write_all(format!("{line}\n").as_bytes());
            self.lost = written.err().map(|e| e.to_string());
        }
    }

    pub fn error(&mut self, line: &str) {
        // Nothing can be said about a standard error that takes nothing.
        let _ = writeln!(self.err, "{line}");
    }

    /// Commander's own writes, whose process leaves before a failure is noticed.
    pub fn write(&mut self, stream: Stream, text: &str) {
        let target = match stream {
            Stream::Stdout => &mut self.out,
            Stream::Stderr => &mut self.err,
        };
        let _ = target.write_all(text.as_bytes());
    }

    /// The end of a command that returned: what is still queued is written, and a standard
    /// output that failed ends the process with the failure.
    pub fn finish(&mut self, code: u8) -> u8 {
        if let Err(e) = self.out.flush() {
            self.lost.get_or_insert(e.to_string());
        }
        let lost = self.lost.take();
        if let Some(why) = &lost {
            self.error(&format!("Error: {why}"));
        }
        // Nothing can be said about a standard error that takes nothing.
        let _ = self.err.flush();
        if lost.is_some() { 1 } else { code }
    }
}

/// Runs `strada preset <argv>` and returns the exit code. `env_path` is the `.env` that `set`
/// writes, relative to the working directory, which is the configuration root.
pub async fn run(argv: &[String], env_path: &str, widths: Widths, console: &mut Console<'_>) -> u8 {
    let (command, arguments, flags) =
        match cli::dispatch(&["strada"], &PRESET_COMMAND, argv, widths) {
            Outcome::Exit { stream, text, code } => {
                console.write(stream, &text);
                return code;
            }
            Outcome::Action {
                command,
                arguments,
                flags,
                ..
            } => (command, arguments, flags),
        };
    let json = flags.contains(&"--json");
    let first = arguments.first().map(String::as_str);
    let code = match command {
        "list" => list(json, console),
        "show" | "set" => {
            let name = first.unwrap_or_default();
            let Some(preset) = get_preset(name) else {
                console.error(&format!(
                    "Unknown preset: \"{name}\". Run \"strada-brain preset list\" to see options."
                ));
                // `process.exit(1)`: what has no room is lost.
                return 1;
            };
            if command == "show" {
                show(preset, json, console)
            } else {
                set(preset, env_path, console).await
            }
        }
        _ => models(first, json, console),
    };
    console.finish(code)
}

/// `console.log(JSON.stringify(value, null, 2))`.
fn print_json(value: &Value, console: &mut Console<'_>) -> u8 {
    match json::stringify_pretty(value, "  ") {
        Ok(text) => {
            console.log(&text);
            0
        }
        Err(e) => failed(&e.message, console),
    }
}

/// What `program.parseAsync().catch` does with an action that threw.
fn failed(message: &str, console: &mut Console<'_>) -> u8 {
    console.error(message);
    1
}

fn list(json: bool, console: &mut Console<'_>) -> u8 {
    let presets = list_presets();
    if json {
        let rows = presets.iter().map(|p| p.to_value()).collect();
        return print_json(&Value::Array(rows), console);
    }
    console.log("\nAvailable System Presets:\n");
    for p in presets {
        console.log(&format!(
            "  {} {} {}",
            pad_end(p.name, 14),
            pad_end(p.label, 22),
            p.description
        ));
    }
    console.log("\nUsage: Set SYSTEM_PRESET=<name> in your .env file");
    console.log("       or run: strada-brain preset set <name>\n");
    0
}

fn show(p: &SystemPreset, json: bool, console: &mut Console<'_>) -> u8 {
    if json {
        return print_json(&p.to_value(), console);
    }
    let dollars = number_to_string;
    console.log(&format!("\n{}", p.label));
    console.log(&"─".repeat(40));
    console.log(&format!("  Description:    {}", p.description));
    console.log(&format!(
        "  Est. Cost:      {}/month",
        p.estimated_monthly_cost
    ));
    console.log(&format!("  Provider Chain: {}", p.provider_chain));
    console.log("  Models:");
    for (provider, model) in p.provider_models {
        console.log(&format!("    {provider}: {model}"));
    }
    console.log("  Delegation:");
    console.log(&format!("    Local:    {}", p.delegation_tier_local));
    console.log(&format!("    Cheap:    {}", p.delegation_tier_cheap));
    console.log(&format!("    Standard: {}", p.delegation_tier_standard));
    console.log(&format!("    Premium:  {}", p.delegation_tier_premium));
    console.log(&format!(
        "  Embedding:  {} / {}",
        p.embedding_provider, p.embedding_model
    ));
    console.log("  Pricing:");
    console.log(&format!(
        "    Chat:      ${}/${} per 1M ({})",
        dollars(p.chat_price.input),
        dollars(p.chat_price.output),
        p.chat_price.model
    ));
    console.log(&format!(
        "    Embedding: ${} per 1M ({})",
        dollars(p.embedding_price.0),
        p.embedding_price.1
    ));
    console.log("");
    0
}

async fn set(p: &SystemPreset, env_path: &str, console: &mut Console<'_>) -> u8 {
    // The name matched exactly, so it is the preset's own.
    let name = p.name;
    // The `.env` holds every API key: merged under its lock and renamed into place.
    let line = [format!("SYSTEM_PRESET={name}")];
    let saved = persist_setup(env_path, &line, &PersistSetupOptions::default()).await;
    if let Err(e) = saved {
        return failed(&e.to_string(), console);
    }
    console.log(&format!("\nPreset set to \"{name}\" ({})", p.label));
    console.log(&format!(
        "Estimated cost: {}/month",
        p.estimated_monthly_cost
    ));
    console.log("Restart Strada Brain to apply.\n");
    0
}

/// What `PROVIDER_MODEL_OPTIONS[name]` is: the lookup reads through the prototype.
enum Entry {
    Models(&'static [ModelOption]),
    /// A function of `Object.prototype`, with its `length`.
    Inherited(u8),
    /// `__proto__`, the prototype itself.
    Prototype,
    Undefined,
}

fn entry(name: &str) -> Entry {
    if let Some((_, models)) = PROVIDER_MODEL_OPTIONS.iter().find(|(p, _)| *p == name) {
        return Entry::Models(models);
    }
    match name {
        "toString" | "toLocaleString" | "valueOf" => Entry::Inherited(0),
        "constructor"
        | "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "__lookupGetter__"
        | "__lookupSetter__" => Entry::Inherited(1),
        "__defineGetter__" | "__defineSetter__" => Entry::Inherited(2),
        "__proto__" => Entry::Prototype,
        _ => Entry::Undefined,
    }
}

fn model_list(models: &[ModelOption]) -> Value {
    Value::Array(models.iter().map(ModelOption::to_value).collect())
}

fn models(provider: Option<&str>, json: bool, console: &mut Console<'_>) -> u8 {
    // An empty name is falsy, so it asks for every provider.
    let provider = provider.filter(|p| !p.is_empty());
    if json {
        let result = match provider.map(entry) {
            Some(Entry::Models(models)) => model_list(models),
            Some(Entry::Inherited(_)) => {
                // `JSON.stringify` of a function is `undefined`.
                console.log("undefined");
                return 0;
            }
            Some(Entry::Prototype) => Value::Object(Object::new()),
            Some(Entry::Undefined) => Value::Array(Vec::new()),
            None => Value::Object(
                PROVIDER_MODEL_OPTIONS
                    .iter()
                    .map(|(name, models)| (*name, model_list(models)))
                    .collect(),
            ),
        };
        return print_json(&result, console);
    }

    let providers: Vec<&str> = match provider {
        Some(one) => vec![one],
        None => PROVIDER_MODEL_OPTIONS.iter().map(|(p, _)| *p).collect(),
    };
    for name in providers {
        let models = match entry(name) {
            Entry::Models([]) | Entry::Undefined | Entry::Inherited(0) => continue,
            Entry::Models(models) => Some(models),
            Entry::Inherited(_) | Entry::Prototype => None,
        };
        console.log(&format!("\n{name}:"));
        let Some(models) = models else {
            return failed("models is not iterable", console);
        };
        for m in models {
            let price = format!(
                "${}/${}",
                number_to_string(m.input_per_1m),
                number_to_string(m.output_per_1m)
            );
            console.log(&format!(
                "  {} {} {} {}",
                pad_end(m.model, 50),
                pad_end(m.tier, 9),
                pad_end(&price, 12),
                m.notes
            ));
        }
    }
    console.log("");
    0
}
