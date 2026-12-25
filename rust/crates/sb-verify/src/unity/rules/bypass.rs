//! `assessFrameworkBypass`: where the project wrote its own version of something the framework
//! ships.

use sb_js::JsError;

use crate::re::Pattern;
use crate::text::join;
use crate::unity::project_fs::{DefaultSceneIo, SceneWiringIo};
use crate::unity::rules::services::is_source_file;
use crate::unity::rules::view_layer::code_of;

/// A thing the project built for itself that Strada.Core already provides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameworkBypass {
    pub what: String,
    pub count: usize,
    pub instead: String,
}

struct BypassRule {
    what: &'static str,
    mine: Pattern,
    theirs: Pattern,
    instead: &'static str,
    floor: usize,
}

fn rules() -> [BypassRule; 3] {
    [
        BypassRule {
            what: "hand-rolled C# events",
            mine: re!(r"\bpublic\s+event\s", "gu"),
            theirs: re!(
                r"\b(?:IEventBus|EventBus|ISignal|SignalBus)\b|\.(?:Publish|Subscribe)\s*[(<]",
                "u"
            ),
            instead: "Strada.Core.Communication (Runtime/Communication) — 11 public types, none used",
            floor: 5,
        },
        BypassRule {
            what: "service-locator lookups beside [Inject]",
            mine: re!(
                r"GameBootstrapper\.Services\s*\??\.\s*TryGet|GameBootstrapper\.Services\s*\??\.\s*Get\b",
                "gu"
            ),
            // Matches an empty text only.
            theirs: re!(r"$^", "u"),
            instead: "the container that already holds them — a controller or service takes them as constructor \
parameters. A system gets only EntityManager and EventBus from SystemRunner unless its type is \
registered in the container, and newer Core fills its [Inject] fields only when that registration \
is builder.RegisterService<T>(). unity_playmode_verify prints one [StradaWiring] line per system \
saying whether each dependency is registered. Read that before adding a fallback",
            floor: 2,
        },
        BypassRule {
            what: "UnityEngine.Debug.Log",
            mine: re!(r"\bDebug\.Log(?:Warning|Error)?\s*\(", "gu"),
            theirs: re!(r"\bStradaLog\b", "u"),
            instead: "Strada.Core.Logging.StradaLog (Runtime/Logging) — levels and LogModule categories",
            floor: 10,
        },
    ]
}

/// `authored`, when given, limits what counts as the project's OWN version to the files this run
/// wrote. Whether the framework's version is used is still read across the project's own code.
pub fn assess_framework_bypass(
    project_path: &str,
    io: Option<&dyn SceneWiringIo>,
    authored: Option<&dyn Fn(&str) -> bool>,
) -> Result<Vec<FrameworkBypass>, JsError> {
    let io = io.unwrap_or(&DefaultSceneIo);
    let assets = join(&[project_path, "Assets"]);
    if !io.exists(&assets) {
        return Ok(Vec::new());
    }

    let tests = re!(r"[/\\]Tests?[/\\]", "u");
    let mut scripts = Vec::new();
    for f in io.list_files(&assets, Some(&is_source_file)) {
        if is_source_file(&f) && !tests.test(&f)? {
            scripts.push(f);
        }
    }
    if scripts.is_empty() {
        return Ok(Vec::new());
    }

    // Comments and string contents are not code.
    let mut sources = Vec::new();
    for script in &scripts {
        // Unreadable file: absence of evidence, not evidence of bypass.
        if let Some(text) = code_of(io, script) {
            sources.push((text, authored.is_none_or(|a| a(script))));
        }
    }

    let mut out = Vec::new();
    'rules: for rule in rules() {
        for (text, _) in &sources {
            if rule.theirs.test(text)? {
                continue 'rules;
            }
        }
        let mut count = 0;
        for (text, mine) in &sources {
            if *mine {
                count += rule.mine.all(text)?.len();
            }
        }
        if count >= rule.floor {
            out.push(FrameworkBypass {
                what: rule.what.to_owned(),
                count,
                instead: rule.instead.to_owned(),
            });
        }
    }
    Ok(out)
}
