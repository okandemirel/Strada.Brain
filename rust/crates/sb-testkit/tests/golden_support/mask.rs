//! What cannot be equal between two runs, replaced by rule, on both sides alike.
//!
//! Every rule names something that also differs between two recordings of the original: ids
//! drawn at random (or hashed from a folder whose name is random), times, durations, the process
//! id and the folders of the run.

use sb_js::json::{Object, Value, stringify};
use sb_js::{JsString, Regex};

/// The rules for a string, applied in this order.
const RULES: &[(&str, &str)] = &[
    // The folder of the original's test file is under `os.tmpdir()`, which vitest keeps in the
    // home; this port's sandbox is its own `TMPDIR`. A text cut short keeps only the start.
    (
        "<home>/strada-vitest-\\w+/golden-run-\\w+(\\.{3})?",
        "<sandbox>$1",
    ),
    ("<home>/strada-vitest-\\w+", "<tmp>"),
    (
        "<sandbox>/strada-(decomposition|tool)-failures",
        "<tmp>/strada-$1-failures",
    ),
    (
        "\\d{4}-\\d\\d-\\d\\dT\\d\\d[:-]\\d\\d[:-]\\d\\d([.-]\\d+)?Z",
        "<time>",
    ),
    (
        "(failures/\\d{4}-\\d\\d-\\d\\d/)\\d{6}-\\d{3}-",
        "$1<time>-",
    ),
    ("(?<![0-9])1[6-9]\\d{11}(?![0-9])", "<ms>"),
    // A file's times, which carry fractions of a millisecond.
    ("<ms>\\.\\d+", "<ms>"),
    // A lease's folder: `task-<8 hex>[-goal-<ms>-<8 hex>]-<uuid>`, a preview of it cut anywhere.
    (
        "task-[0-9a-f]{8}-goal-<ms>-[0-9a-f]{8}(-[0-9a-f-]*)?",
        "task-<lease>",
    ),
    (
        "task-[0-9a-f]{8}-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f-]*",
        "task-<lease>",
    ),
    (
        "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
        "<uuid>",
    ),
    ("goal_<ms>_[0-9a-z]+", "goal_<id>"),
    ("task_[0-9a-f]{8}", "task_<id>"),
    ("seed_<ms>_[0-9a-f]{8}", "seed_<ms>_<id>"),
    // Vaults are named by a hash of their folder, knowledge notes by a hash of their content.
    ("(generic|knowledge):[0-9a-f]{8}", "$1:<hash>"),
    ("-[0-9a-f]{8}\\.md", "-<hash>.md"),
    ("lease-changes/[0-9a-f]{8}", "lease-changes/<id>"),
    ("(\\\\?\"reviewId\\\\?\": ?\\\\?\")[0-9a-f]{8}", "$1<id>"),
    ("(## Project/World Memory=)\\d+", "$1<n>"),
    // The words of the project's folder, as the replay context keeps them.
    (
        "(projectWorldFingerprint\\\\*\": ?\\\\*\"root )[a-z0-9_ ]*?(?=project\\b)",
        "$1<folders> ",
    ),
    // What the `node` on PATH prints of its own insides when a script of a run crashes.
    ("(\n    at [^\n]*node:internal[^\n]*)+", "\n    at <node>"),
    ("Node\\.js v[0-9.]+", "Node.js v<version>"),
    // Texts the product cuts at a fixed length, at or after a run folder's path: where the cut
    // falls goes with the folder's length, which may leave the path whole, cut or unmarked.
    // One rule for each place a run has such a cut, each dropping what follows it.
    // A failed call in the recent execution memory, and the crash as consolidation hears it.
    (
        "(?<![^\\n])(- FAIL file_write: Error: Path resolves outside the project directory \\()[^\\n]*",
        "$1<cut>",
    ),
    ("(--- stderr --- )[^\\n]*", "$1<cut>"),
    // The refused write, last in a reviewer's request.
    (
        "(\\[ERROR RECOVERY: file_write\\]\\nError: Path resolves outside the project directory \\()[^\\n]*$",
        "$1<cut>",
    ),
    // The error kept with a step of a trajectory.
    (
        "(\"message\":\"(?:Error: Path resolves outside the project directory \\(|\\$ node app\\.js\\\\nExit code: 1 \\| Duration: [0-9]+ms\\\\n\\\\n--- stderr ---\\\\n))(?:[^\"\\\\]|\\\\.)*(?=\"\\}\\})",
        "$1<cut>",
    ),
    // The crash among the failure signals a worker is sent back with.
    ("(--- stderr ---\\n)[^\\n]*(?=\\n\\nTask type)", "$1<cut>"),
    // The first hundred characters of the crash, in the correction learnt from it.
    ("(--- stderr ---\\n)[^\"]*?(?=\" then succeeded)", "$1<cut>"),
    // The crash as a reviewer is told of it, last in its request.
    (
        "(ReferenceError: lantern is not defined\\n    at )[^\\n]*$",
        "$1<cut>",
    ),
    // A bench of eight hours, said in the first minute after it began or just past that minute.
    ("(?<=(?:in|:) )7h 59m", "8h 0m"),
    // The day of the run: in the folder of a day's note and where the identity says it was made.
    ("(knowledge/)\\d{4}-\\d\\d-\\d\\d", "$1<day>"),
    ("(\\*\\*Created:\\*\\* )\\d{4}-\\d\\d-\\d\\d", "$1<day>"),
    // After the rule above, which finds an archived answer by that folder.
    ("(failures/)\\d{4}-\\d\\d-\\d\\d", "$1<day>"),
    // Durations.
    ("(Duration: )\\d+(ms)", "$1<n>$2"),
    ("(\\\\*\"durationMs\\\\*\": ?)\\d+", "$1<n>"),
    // The same number is the line's `waitMs`, which is compared ([`time_left`]).
    ("(; waiting )\\d+(ms for soonest recovery)", "$1<n>$2"),
];

/// Members whose numbers are how long something took, or the process that did it.
const MEASURED: [&str; 5] = [
    "ms",
    "durationMs",
    "duration_ms",
    "retrieval_time_ms",
    "owner_pid",
];
/// What is left of a cooldown that began at a round time before: compared rounded up, to ten
/// seconds under a minute and to a minute above.
const LEFT_OF_A_COOLDOWN: [&str; 2] = ["waitMs", "waitingOutProviderCooldownMs"];

fn time_left(ms: f64) -> f64 {
    let unit = if ms > 60_000.0 { 60_000.0 } else { 10_000.0 };
    (ms / unit).ceil() * unit
}

/// Sizes of a prompt that names the run's folders, whose paths are longer or shorter from run to
/// run; the prompts themselves are compared whole.
const PROMPT_SIZES: [&str; 7] = [
    "largestMessageChars",
    "historyChars",
    "baseChars",
    "totalChars",
    "promptChars",
    "turnContextChars",
    "contextLayersChars",
];

/// The text with each half of a surrogate pair named, so that one side's half is not taken for
/// the other's U+FFFD. An error's message is a whole text in the port, so the harness's own error
/// about a call that is not in the script holds U+FFFD there.
fn without_halves(text: &JsString) -> String {
    if text.to_utf8().is_some() {
        return text.to_string_lossy();
    }
    if text
        .to_string_lossy()
        .contains("golden run: unscripted provider call")
    {
        return text.to_string_lossy();
    }
    char::decode_utf16(text.units().iter().copied())
        .map(|unit| match unit {
            Ok(whole) => whole.to_string(),
            Err(half) => format!("<half {:x}>", half.unpaired_surrogate()),
        })
        .collect()
}

fn cut_observation(output: Value) -> Value {
    let Some(text) = output.as_str().map(|t| t.to_string_lossy()) else {
        return output;
    };
    let sites = [
        "ReferenceError: lantern is not defined\n    at ",
        "[ERROR RECOVERY: file_write]\nError: Path resolves outside the project directory (",
    ];
    for at in sites {
        if let Some((before, _)) = text.split_once(at) {
            return format!("{before}{at}<cut>").as_str().into();
        }
    }
    output
}

pub struct Mask {
    /// The run's folders and their marks, longest first; none for the recording, which is
    /// masked already.
    folders: Vec<(String, &'static str)>,
    /// The machine this side ran on, which is what a budget owner's row must name.
    host: String,
    rules: Vec<(Regex, &'static str)>,
}

impl Mask {
    pub fn new(folders: Vec<(String, &'static str)>, host: String) -> Self {
        let rules = RULES
            .iter()
            .map(|(source, to)| (Regex::new(source, "g").unwrap(), *to))
            .collect();
        Self {
            folders,
            host,
            rules,
        }
    }

    pub fn text(&mut self, text: &str) -> String {
        let mut out = text.to_owned();
        for (folder, mark) in &self.folders {
            // A JSON text, or one inside another, writes Windows' `\` twice over.
            if cfg!(windows) {
                let once = folder.replace('\\', "\\\\");
                out = out.replace(&once.replace('\\', "\\\\"), mark);
                out = out.replace(&once, mark);
                out = out.replace(&folder.replace('\\', "/"), mark);
            }
            out = out.replace(folder.as_str(), mark);
        }
        if cfg!(windows) {
            out = self.slashed_below_the_folders(&out);
        }
        for (rule, to) in &mut self.rules {
            out = rule.replace(&out, to).unwrap();
        }
        out
    }

    /// The original joins with `\` on Windows where the recording has `/`: below a run folder's
    /// mark the separators are read as `/`.
    fn slashed_below_the_folders(&mut self, text: &str) -> String {
        let mut below = Regex::new(
            "(<(?:project|leases|memory|run|sandbox|repo|tmp|home)>)((?:\\\\+[A-Za-z0-9_.<>$-]+)+)",
            "g",
        )
        .unwrap();
        let mut separators = Regex::new("\\\\+", "g").unwrap();
        // The names in a lease's `review.json`, which `relative()` spells.
        let mut named = Regex::new("\"path\": ?\"[^\"]*", "g").unwrap();
        let mut slashed = |pattern: &mut Regex, text: &str| {
            pattern
                .replace_with(text, |found| {
                    let path = found.groups.first().cloned().flatten().unwrap_or_default();
                    separators.replace(&path, "/").unwrap()
                })
                .unwrap()
        };
        let out = slashed(&mut below, text);
        slashed(&mut named, &out)
    }

    pub fn value(&mut self, key: &str, value: &Value) -> Value {
        match value {
            Value::String(s) => {
                Value::String(JsString::from(self.text(&without_halves(s)).as_str()))
            }
            Value::Number(n) if MEASURED.contains(&key) && *n >= 0.0 => "<n>".into(),
            Value::Number(n) if LEFT_OF_A_COOLDOWN.contains(&key) => Value::Number(time_left(*n)),
            Value::Number(_) if PROMPT_SIZES.contains(&key) => "<n>".into(),
            Value::Number(n) if *n > 1.6e12 && *n < 2.2e12 => "<ms>".into(),
            Value::Array(items) => Value::Array(items.iter().map(|v| self.value("", v)).collect()),
            Value::Object(members) => {
                let mut out = Object::new();
                // A row of `identity_state` that counts the time the process was up.
                let uptime = members
                    .get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|k| k.to_string_lossy() == "cumulative_uptime_ms");
                // A failed call's text names the run's folders, so its size goes with theirs.
                let failed = members.get("ok") == Some(&Value::Bool(false));
                // A program's result states how long it took, so its size counts those digits.
                let timed = members
                    .get("tool")
                    .and_then(Value::as_str)
                    .is_some_and(|tool| tool.to_string_lossy() == "shell_exec");
                for (name, member) in members.iter() {
                    let name = name.to_string_lossy();
                    let masked =
                        if (uptime && name == "value") || ((failed || timed) && name == "bytes") {
                            "<n>".into()
                        } else if name == "owner_host"
                            && member
                                .as_str()
                                .is_some_and(|host| host.to_string_lossy() == self.host)
                        {
                            "<host>".into()
                        } else if name == "output" {
                            // An observation keeps the first 500 characters of a crash or a refusal,
                            // and the cut moves with the lengths of the paths before it.
                            cut_observation(self.value(&name, member))
                        } else {
                            self.value(&name, member)
                        };
                    out.insert(self.text(&name).as_str(), masked);
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    /// A folder's files, `{name: content}`, as `[name, content]` pairs: sorted after masking,
    /// because names drawn at random sort differently every run, and two of them may be masked
    /// to one name.
    pub fn files(&mut self, files: &Value) -> Value {
        let mut pairs: Vec<(String, Value)> = files
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, content)| (self.text(&name.to_string_lossy()), self.value("", content)))
            .collect();
        pairs.sort_by_cached_key(|(name, content)| (name.clone(), stringify(content).unwrap()));
        Value::Array(
            pairs
                .into_iter()
                .map(|(name, content)| Value::Array(vec![name.as_str().into(), content]))
                .collect(),
        )
    }
}
