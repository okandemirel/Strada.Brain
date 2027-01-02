//! The scripts. Each boots one daemon on a small invented project and talks to it.

use std::io::Write;
use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_replay::shadow::{Bench, Input, Seed};

use super::script::Web;
use super::sink::{self, Call};
use super::{run, world};

pub type Script = (&'static str, fn(&str));

pub const ALL: &[Script] = &[
    ("index-search", index_search),
    ("voice-disabled", voice_disabled),
    ("voice-cloud-without-a-key", voice_cloud_without_a_key),
    ("voice-local", voice_local),
    ("learning", learning),
];

/// One turn: what the user says, its attachments as `(name, type, bytes)`, and a part of the
/// frame that ends it.
struct Turn {
    text: String,
    attached: Vec<(String, &'static str, Vec<u8>)>,
    until: &'static str,
}

fn said(text: &str) -> Turn {
    Turn {
        text: text.to_owned(),
        attached: Vec::new(),
        until: "Recorded reply.",
    }
}

const CALLS: &[Call] = &[
    (
        "[find]",
        "code_search",
        r#"{"query":"dependency injection container builder register lifetime"}"#,
    ),
    (
        "[recall]",
        "memory_search",
        r#"{"query":"which script holds the player"}"#,
    ),
    ("[look]", "file_read", r#"{"path":"Assets/notes.md"}"#),
];

/// The environment every script here adds.
fn env(bench: &Bench, more: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    let sink = bench.sink_origin().expect("a sink");
    let mut out = vec![
        ("RAG_ENABLED", "true".to_owned()),
        ("EMBEDDING_MODEL", "all-minilm".to_owned()),
        ("EMBEDDING_BASE_URL", sink),
        // The default mode says where a turn is 1.5 s into it, and again 4 s later: on a slow
        // machine one side would then send a note the other does not. W10-CMP1 and CMP3 compare
        // those notes.
        ("INTERACTION_MODE", "standard".to_owned()),
    ];
    for (name, value) in more {
        out.retain(|(held, _)| held != name);
        out.push((name, (*value).to_owned()));
    }
    out
}

/// An invented project whose C# files all stand in one folder: the order in which a walk of the
/// original meets the files of several folders goes with the disk, and the index keeps it.
fn project() -> Vec<(String, Seed)> {
    [
        (
            "Assets/Scripts/ContainerBuilder.cs",
            "namespace Game.DI\n{\n  /// <summary>Registers a service with its lifetime.</summary>\n  public \
             sealed class ContainerBuilder\n  {\n    public ContainerBuilder Register<T>(Lifetime lifetime) \
             where T : class { return this; }\n  }\n  public enum Lifetime { Singleton, Transient }\n}\n",
        ),
        (
            "Assets/Scripts/PlayerSpawner.cs",
            "\u{feff}using UnityEngine;\r\nnamespace Game { public class PlayerSpawner : MonoBehaviour { \
             void Awake() { Spawn(); } void Spawn() { var greeting = \"Işık \u{1f680}\"; } } }\r\n",
        ),
        (
            "Assets/Scripts/ScoreKeeper.cs",
            "namespace Game { public class ScoreKeeper { int total; public void Add(int points) { total \
             += points; } } }\n",
        ),
        ("Assets/notes.md", "# Notes\n\n## Player\n\nThe spawner holds the player.\n"),
    ]
    .into_iter()
    .map(|(name, text)| (format!("project/{name}"), Seed::text(text)))
    .collect()
}

fn input(bench: &Bench, web: u16, more: &[(&'static str, &str)]) -> Input {
    let env = env(bench, more);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut input = world::input(bench, web, &env);
    input.files.extend(project());
    // Where the product's install holds the script of the port's helper process. A link, so
    // that the index of the install leaves it out.
    const HELPER: &str = "rust/crates/sb-nodehost/nodehost";
    input.files.push((
        format!("install/{HELPER}"),
        Seed::Link(format!("{}/{HELPER}", world::repository())),
    ));
    input
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let n = (0..3).fold(0u32, |n, i| {
            n << 8 | u32::from(three.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            if i <= three.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn frame(turn: &Turn, id: usize) -> String {
    let attached: Vec<String> = turn
        .attached
        .iter()
        .map(|(name, mime, bytes)| {
            format!(
                r#"{{"name":{},"type":"{mime}","data":"{}"}}"#,
                world::quoted(name),
                base64(bytes)
            )
        })
        .collect();
    format!(
        r#"{{"type":"message","text":{},"clientMessageId":"m{id}","attachments":[{}]}}"#,
        world::quoted(&turn.text),
        attached.join(",")
    )
}

/// Boots, waits for `booted` to have stood in the log and says the turns one after another.
fn talk(bench: &Bench, web: u16, name: &str, input: &Input, booted: &[&str], turns: &[Turn]) {
    let has = run::Has {
        index: booted.contains(&INDEXED),
        original_store: input
            .files
            .iter()
            .any(|(f, _)| f == "home/memory/learning.db"),
    };
    run::compare(bench, web, name, has, |side| {
        let mut frames = Vec::new();
        let effects = bench.drive(&side, input, |running| {
            running.wait_for("the boot's detached work", |r| {
                let log = r.stdout();
                // The project's vault, the framework's and the knowledge vault: the prompt
                // is written anew where one ends after it was first written.
                booted.iter().all(|line| log.contains(line))
                    && log.matches("async init complete").count() >= 3
            })?;
            let mut client = Web::open(running, web)?;
            client.rest(running)?;
            for (i, turn) in turns.iter().enumerate() {
                client.send(&frame(turn, i), running)?;
                client.until(running, "the end of the turn", |f| f.contains(turn.until))?;
                client.rest(running)?;
            }
            frames = client.frames;
            Ok(())
        });
        (effects.unwrap_or_else(|e| panic!("{e}")), frames)
    });
}

fn started(name: &str, calls: &'static [Call]) -> (Bench, u16) {
    let bench = run::bench(name)
        .with_sink(sink::provider(run::ollama(), calls))
        .unwrap();
    (bench, world::free_port())
}

const INDEXED: &str = "Initial RAG indexing complete";

fn index_search(name: &str) {
    let (bench, web) = started(name, CALLS);
    let input = input(&bench, web, &[]);
    let turns = [
        said("Which module holds the player?"),
        said("[find] How is a service registered?"),
        said("[recall] What did I ask about the player?"),
    ];
    talk(&bench, web, name, &input, &[INDEXED], &turns);
}

/// Bytes that pass for a WAV file by its first twelve.
fn stub_wave() -> Vec<u8> {
    let mut out = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
    out.resize(44, 0);
    out
}

fn voice(text: &str, until: &'static str) -> Turn {
    Turn {
        text: text.to_owned(),
        attached: vec![("note.wav".to_owned(), "audio/wav", stub_wave())],
        until,
    }
}

fn voice_disabled(name: &str) {
    let (bench, web) = started(name, &[]);
    let input = input(
        &bench,
        web,
        &[("STT_MODE", "disabled"), ("RAG_ENABLED", "false")],
    );
    let turns = [
        voice("", "Voice transcription is disabled"),
        voice("With words beside it.", "Recorded reply."),
    ];
    talk(&bench, web, name, &input, &[], &turns);
}

fn voice_cloud_without_a_key(name: &str) {
    let (bench, web) = started(name, &[]);
    let input = input(
        &bench,
        web,
        &[("STT_MODE", "cloud"), ("RAG_ENABLED", "false")],
    );
    let turns = [
        voice("", "Voice transcription is unavailable"),
        voice("With words beside it.", "Recorded reply."),
    ];
    talk(&bench, web, name, &input, &[], &turns);
}

/// The spoken files of `SB_LIVE1_AUDIO`, by name, with the type their ending stands for.
fn spoken(folder: &str) -> Vec<(String, &'static str, Vec<u8>)> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("the audio folder")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let mime = match name.rsplit('.').next().unwrap_or_default() {
                "wav" => "audio/wav",
                "mp3" => "audio/mpeg",
                "ogg" => "audio/ogg",
                "webm" => "audio/webm",
                "m4a" => "audio/mp4",
                "flac" => "audio/flac",
                other => panic!("{other}: no type for it"),
            };
            let bytes = std::fs::read(format!("{folder}/{name}")).expect("the audio");
            (name, mime, bytes)
        })
        .collect()
}

/// The folder of this machine's PATH that holds `program`.
fn folder_of(program: &str) -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .find(|folder| std::path::Path::new(folder).join(program).is_file())
        .unwrap_or_else(|| panic!("{program} is not on PATH"))
        .to_owned()
}

fn voice_local(name: &str) {
    let (Ok(audio), Ok(cache), Some(_)) = (
        std::env::var("SB_LIVE1_AUDIO"),
        std::env::var("SB_LIVE1_STT_CACHE"),
        run::ollama(),
    ) else {
        println!(
            "{name}: NOT RUN, it needs a speech model and FFmpeg: set SB_LIVE1_OLLAMA, \
             SB_LIVE1_AUDIO and SB_LIVE1_STT_CACHE"
        );
        return;
    };
    let (bench, web) = started(name, &[]);
    // The real FFmpeg, which need not stand in a system folder: its folder comes last.
    let mut input = input(
        &bench,
        web,
        &[
            ("STT_MODE", "local"),
            ("STT_CACHE_DIR", &cache),
            ("RAG_ENABLED", "false"),
        ],
    );
    let ffmpeg = folder_of("ffmpeg");
    for (name, value) in &mut input.env {
        if name == "PATH" {
            *value = format!("{value}:{ffmpeg}");
        }
    }
    let files = spoken(&audio);
    assert!(!files.is_empty(), "no audio");
    let mut turns: Vec<Turn> = files
        .iter()
        .map(|file| Turn {
            text: String::new(),
            attached: vec![file.clone()],
            until: "Recorded reply.",
        })
        .collect();
    // Two in one message with words beside them, and one FFmpeg cannot read.
    turns.push(Turn {
        text: "Two notes.".to_owned(),
        attached: files.iter().take(2).cloned().collect(),
        until: "Recorded reply.",
    });
    turns.push(voice("", "Voice transcription is unavailable"));
    talk(&bench, web, name, &input, &[], &turns);
}

/// The store, made by the original, as bytes: the same for both sides.
fn store(bench: &Bench) -> Vec<u8> {
    let instincts = [
        (
            "instinct_spawner",
            "Spawner waits for the scene",
            "active",
            0.92,
            "NullReferenceException in PlayerSpawner when the scene loads",
            "Look the player prefab up in Start, after the scene is ready.",
        ),
        (
            "instinct_meta",
            "Keep meta files",
            "proposed",
            0.55,
            "A moved asset lost its references",
            "Move the meta file together with the asset.",
        ),
    ];
    let held: Vec<Value> = instincts
        .iter()
        .map(|(id, name, status, confidence, trigger, action)| {
            let text = format!("{trigger} {action}");
            let vector = match run::ollama() {
                Some(at) => sink::embedded(&at, &text),
                None => sink::numbers(&sink::vector(&text)),
            };
            sb_replay::object([
                ("id", Value::from(*id)),
                ("name", Value::from(*name)),
                ("status", Value::from(*status)),
                ("confidence", Value::from(*confidence)),
                ("triggerPattern", Value::from(*trigger)),
                ("action", Value::from(*action)),
                ("embedding", vector),
            ])
        })
        .collect();
    let made = sb_replay::TempDir::new().unwrap();
    let db = format!("{}/learning.db", made.path());
    let asked = sb_replay::object([
        ("db", Value::from(db.as_str())),
        (
            "project",
            Value::from(format!("{}/project", bench.root()).as_str()),
        ),
        ("instincts", Value::Array(held)),
    ]);
    let repository = world::repository();
    let mut seed = Command::new("node")
        .args(["--no-deprecation", "--import", "tsx"])
        .arg("rust/fixtures/sb-speech/W12-LIVE1/seed-learning.ts")
        .current_dir(&repository)
        .env("STRADA_HOME", made.path())
        .stdin(Stdio::piped())
        .spawn()
        .expect("node");
    seed.stdin
        .take()
        .unwrap()
        .write_all(json::stringify(&asked).unwrap().as_bytes())
        .unwrap();
    assert!(seed.wait().unwrap().success(), "the store was not made");
    std::fs::read(db).expect("the store")
}

fn learning(name: &str) {
    let (bench, web) = started(name, CALLS);
    let mut input = input(&bench, web, &[("STRADA_VAULT_ENABLED", "true")]);
    input.files.push((
        "home/memory/learning.db".to_owned(),
        Seed::File {
            bytes: store(&bench),
            mode: 0o644,
        },
    ));
    let turns = [
        said("[look] NullReferenceException in PlayerSpawner when the scene loads."),
        said("[look] What do the notes say about PlayerSpawner?"),
        said("Thanks, that worked."),
    ];
    talk(&bench, web, name, &input, &[INDEXED], &turns);
}
