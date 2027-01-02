//! One script: its bench, and the comparison with the recording or, live, of both sides.

use std::path::{Path, PathBuf};

use sb_js::json::{self, Value};
use sb_replay::shadow::{Bench, Effects, Side};

use super::{expected, normal, world};

pub type Sections = Vec<(String, Vec<String>)>;

/// What a script's home holds, which the expected differences go with.
#[derive(Clone, Copy, Default)]
pub struct Has {
    /// A vector index of the project.
    pub index: bool,
    /// A learning store the original made before the run.
    pub original_store: bool,
}

/// The Ollama that answers the embeddings, when the run is a live one.
pub fn ollama() -> Option<String> {
    std::env::var("SB_LIVE1_OLLAMA")
        .ok()
        .filter(|v| !v.is_empty())
}

pub fn bench(name: &str) -> Bench {
    Bench::at(&format!("/tmp/sb-live1/{name}"))
        .unwrap()
        .with_databases(Box::new(|file| {
            let connection = sb_sqlite::open_database(file).map_err(|e| e.to_string())?;
            sb_replay::schema::dump(|sql| {
                sb_sqlite::all(&connection, sql, &[])
                    .map(|rows| rows.into_iter().map(Value::Object).collect())
                    .map_err(|e| e.to_string())
            })
        }))
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-speech/W12-LIVE1"
    ))
    .join(format!("{name}.json"))
}

fn record(out: &Path, name: &str, sections: &Sections) {
    let held = sections
        .iter()
        .map(|(section, lines)| {
            Value::Array(vec![
                Value::from(section.as_str()),
                Value::Array(lines.iter().map(|l| Value::from(l.as_str())).collect()),
            ])
        })
        .collect();
    let case = sb_replay::object([
        ("name", name.into()),
        ("op", "shadow".into()),
        ("ok", Value::Array(held)),
    ]);
    let all = sb_replay::object([("cases", Value::Array(vec![case]))]);
    std::fs::write(out, format!("{}\n", json::stringify(&all).unwrap())).expect("the fixture");
}

fn recorded(name: &str) -> Sections {
    let cases = sb_replay::load_here(&fixture(name)).expect("a recording");
    let case = cases
        .into_iter()
        .find(|c| c.name == name)
        .expect("the case");
    let sb_replay::Outcome::Ok(Value::Array(ref sections)) = case.expect else {
        panic!("{name}: not sections");
    };
    let text = |v: &Value| v.as_str().map(|s| s.to_string_lossy()).unwrap();
    sections
        .iter()
        .map(|section| {
            let Value::Array(pair) = section else {
                panic!("{name}: not a pair");
            };
            let Some(Value::Array(lines)) = pair.get(1) else {
                panic!("{name}: no lines");
            };
            (text(&pair[0]), lines.iter().map(text).collect())
        })
        .collect()
}

/// `YYYY-MM-DD` of now in UTC.
fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970");
    sb_js::date::to_iso_string((now.as_millis() as f64).trunc())
        .expect("a date")
        .chars()
        .take(10)
        .collect()
}

/// Lines of the jobs that run beside the boot: the index of the project, the compaction of the
/// memory and the start of the vaults. Where one stands among the boot's lines goes with how
/// long the disk takes, as the golden runs of W10-ITG2 found; that each is said stays compared.
const BESIDE: &[&str] = &[
    "[RAGPipeline]",
    "[HNSWVectorStore]",
    "Initial RAG indexing complete",
    "Framework documentation indexed",
    "[vault] registered dev-knowledge vault",
    "async init complete for",
    "Registered plugin",
];

/// The framework's sync runs beside the boot too. Where it ends after the prompt was first
/// written, the line about the trimmed section is said once and not twice, so of these two
/// only that they are said is compared.
const SYNC: &[&str] = &[
    "Framework Knowledge Layer synced",
    "Framework knowledge section trimmed",
];

fn apart(sections: Sections) -> Sections {
    // `mkdtemp`'s six letters, which FFmpeg's command line states.
    let mut folder = sb_js::Regex::new(r"strada-stt-[A-Za-z0-9]{6}", "g").unwrap();
    let mut masked = |line: &String| {
        folder.set_last_index(0);
        folder
            .replace(line, "strada-stt-<made>")
            .expect("a pattern that ends")
    };
    // The address of a decoder, which FFmpeg's messages state.
    let mut address = sb_js::Regex::new(r"(?<= @ )0x[0-9a-f]+", "g").unwrap();
    // The nanoseconds of ONNX runtime's own warnings, behind the time already masked.
    let mut nanos = sb_js::Regex::new(r"(?<=<log-time>)\.\d{9}(?= \[W:onnxruntime)", "g").unwrap();
    // A chunk's id is 32 hexadecimal digits; where thirteen of them read as a time, the time's
    // mask has taken them before the id's could.
    let mut chunk = sb_js::Regex::new(
        r"(?<=')[0-9a-f]*<epoch-ms>[0-9a-f]*(?=' \| 'knowledge/)",
        "g",
    )
    .unwrap();
    // A row's id, numbered in the order the rows stand.
    let mut row = sb_js::Regex::new(r"<uuid \d+>", "g").unwrap();
    let mut out = Vec::new();
    for (name, lines) in sections {
        let mut lines: Vec<String> = lines.iter().map(&mut masked).collect();
        for line in &mut lines {
            chunk.set_last_index(0);
            *line = chunk
                .replace(line, "<chunk-id>")
                .expect("a pattern that ends");
            nanos.set_last_index(0);
            *line = nanos.replace(line, "").expect("a pattern that ends");
            address.set_last_index(0);
            *line = address
                .replace(line, "<address>")
                .expect("a pattern that ends");
        }
        // The rows of the retrievals are sorted by the measured time before it is masked, so
        // their order is the clock's.
        // The full-text table numbers its rows as the notes came: which of two the file watch
        // meets first goes with which write comes first.
        if name.ends_with("_fts_content") || name.ends_with("_fts_docsize") {
            let mut number = sb_js::Regex::new(r"^\d+ \| ", "").unwrap();
            for line in &mut lines {
                *line = number.replace(line, "").expect("a pattern that ends");
            }
            lines.sort();
        }
        if name.ends_with("rows retrieval_metrics") {
            for line in &mut lines {
                row.set_last_index(0);
                *line = row.replace(line, "<uuid>").expect("a pattern that ends");
            }
            lines.sort();
        }
        if name != "log" && name != "home/.strada/strada-brain.log" {
            out.push((name, lines));
            continue;
        }
        let holds = |line: &String, parts: &[&str]| parts.iter().any(|p| line.contains(p));
        let (mut beside, kept): (Vec<String>, Vec<String>) = lines
            .into_iter()
            .partition(|line| holds(line, BESIDE) || holds(line, SYNC));
        // A line of the log file states its time inside, which is already masked.
        beside.sort();
        let mut said = std::collections::HashSet::new();
        beside.retain(|line| !holds(line, SYNC) || said.insert(without_time(line)));
        out.push((format!("{name}, beside the boot"), beside));
        out.push((name, kept));
    }
    out
}

/// A console line without the time it starts with.
fn without_time(line: &str) -> String {
    line.trim_start_matches("<log-time> ").to_owned()
}

/// What stays different where a vector store holds something: the graph file of hnswlib against
/// the manifest of the port's exact index (W4-RET1), for the memory and for the project's index.
fn stays(has: Has) -> Vec<expected::Expected> {
    const RET1: &str = "W4-RET1: the port has the one exact vector index";
    let mut out = expected::all();
    out.retain(|(_, part, _)| *part != "96 bytes");
    // A learning store the original made already holds the tables the port leaves out.
    if has.original_store {
        out.retain(|(section, _, why)| {
            !(why.starts_with("W5-LRN1") && section.starts_with("home/memory/learning.db"))
        });
    }
    out.push((
        "home/memory/agentdb/hnsw/hnsw.index",
        "only original: ",
        RET1,
    ));
    if has.index {
        const INDEX: &str = "home/memory/vectors/hnsw/hnsw.index";
        const METADATA: &str = "home/memory/vectors/hnsw/metadata.json";
        out.extend([
            (INDEX, "only original: ", RET1),
            (INDEX, "strada-exact-v1", RET1),
            (METADATA, "\"indexFormat\":\"hnswlib\"", RET1),
            (METADATA, "\"indexFormat\":\"strada-exact-v1\"", RET1),
            (METADATA, "\"quantizedVectors\":[]", RET1),
        ]);
    }
    out
}

/// The system's own, on macOS: a process that has loaded the ONNX runtime may abort in its
/// native teardown, after the daemon has shut down. The original loads the model in its own
/// process; the port in a helper's, so its daemon cannot end that way. Only that signal together
/// with that line is read as a clean exit.
fn aborted_in_teardown(effects: &mut Effects) {
    const SIGABRT: i32 = 6;
    const LINE: &str = "libc++abi: terminating due to uncaught exception of type \
                        std::__1::system_error: mutex lock failed: Invalid argument";
    let stderr = String::from_utf8_lossy(&effects.stderr).into_owned();
    if !cfg!(target_os = "macos") || effects.exit.signal != Some(SIGABRT) || !stderr.contains(LINE)
    {
        return;
    }
    println!("the original aborted in the ONNX runtime's teardown, which is macOS's own");
    effects.exit.code = Some(0);
    effects.exit.signal = None;
    let kept: Vec<&str> = stderr
        .split_inclusive('\n')
        .filter(|line| !line.starts_with(LINE))
        .collect();
    effects.stderr = kept.concat().into_bytes();
}

/// With `SB_LIVE1_REPORT=<prefix>`, both sides' sections as text, for a reader.
fn keep(name: &str, side: &str, sections: &Sections) {
    if let Ok(prefix) = std::env::var("SB_LIVE1_REPORT") {
        std::fs::write(format!("{prefix}.{name}.{side}"), normal::written(sections)).unwrap();
    }
}

/// Runs `run` for both sides (live), for the original alone (recording), or for the port against
/// the recording.
pub fn compare(
    bench: &Bench,
    web: u16,
    name: &str,
    has: Has,
    mut run: impl FnMut(Side) -> (Effects, Vec<String>),
) {
    let mut sections = |side: Side| {
        let (mut effects, frames) = run(side);
        aborted_in_teardown(&mut effects);
        let sink = bench.sink_origin().expect("a sink");
        let places = vec![
            (format!("{}/install/src", bench.root()), "<src>"),
            (format!("{}/src", world::repository()), "<src>"),
            (world::repository(), "<repo>"),
            (bench.root(), "<root>"),
            (sink.clone(), "<sink>"),
            (sink.replace("http://", ""), "<sink-host>"),
            (web.to_string(), "<web>"),
            // The day of the run, which a memory's line states.
            (format!("{} [chat:", today()), "<today> [chat:"),
        ];
        apart(normal::sections(&effects, &frames, places))
    };
    let out = std::env::var_os("SB_LIVE1_RECORD")
        .map(PathBuf::from)
        .filter(|out| {
            let stem = out.file_stem().and_then(|stem| stem.to_str());
            stem.is_some_and(|stem| stem.strip_suffix(".macos").unwrap_or(stem) == name)
        });
    if std::env::var_os("SB_LIVE1_RECORD").is_some() && out.is_none() {
        return;
    }
    if let Some(out) = out {
        record(&out, name, &sections(world::original()));
        return;
    }
    let expected_here = stays(has);
    let left = if ollama().is_some() {
        let original = sections(world::original());
        keep(name, "original", &original);
        let port = sections(world::port_side());
        keep(name, "port", &port);
        normal::against(normal::report(&original, &port), &expected_here)
    } else {
        let port = sections(world::port_side());
        keep(name, "port", &port);
        normal::against(normal::report(&recorded(name), &port), &expected_here)
    };
    assert!(
        left.is_empty(),
        "{name}: {} differences:\n{}",
        left.len(),
        left.join("\n")
    );
    println!("{name}: the same");
}
