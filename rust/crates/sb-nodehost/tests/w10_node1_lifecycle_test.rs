//! W10-NODE1: what no recording shows — when the helper starts, its end during a call, what a
//! reload lets go of, the shipped skills and the helper's own streams.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::rc::Rc;
use std::time::Instant;

use common::node1::{cases, member, text};
use common::{TempDir, context, helper, helper_spec};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::skill_loader::ToolModuleImporter;
use sb_js::json::{Object, Value, stringify};
use sb_nodehost::helper::{
    Helper, HelperSpec, LOST_MESSAGE, NodeSttModules, NodeToolModuleImporter,
};
use sb_rt::{Task, set_timeout};
use sb_speech::core::local_stt_engine::{Samples, SttModules};

fn importer(helper: &Helper, bundled: &str) -> NodeToolModuleImporter {
    let env = ProcessEnv::from_entries(Vec::new());
    NodeToolModuleImporter::new(helper.clone(), bundled, EnvHost::system(env))
}

async fn tools(importer: &NodeToolModuleImporter, entry: &str) -> Vec<Rc<dyn ITool>> {
    let module = importer.import(entry, 1).await.unwrap();
    module.default.or(module.tools).unwrap()
}

async fn call(tool: &Rc<dyn ITool>) -> String {
    match tool.execute(Object::new(), context()).await {
        Ok(result) => result.content.to_string_lossy(),
        Err(error) => format!("error: {}", error.message),
    }
}

async fn tick() {
    let done: Task<()> = Task::pending();
    let settle = done.clone();
    set_timeout(20.0, move || settle.settle(()));
    done.await;
}

fn shipped_dir() -> String {
    sb_js::path::join(&[env!("CARGO_MANIFEST_DIR"), "../sb-extensions/bundled"])
}

/// The shipped skills are the Rust tools, declared as the original's are, and start no helper.
#[test]
fn the_shipped_skills_need_no_helper() {
    sb_rt::run(async {
        let helper = helper();
        let importer = importer(&helper, &shipped_dir());
        let recorded = cases();
        let names = [
            "file-utils",
            "github-utils",
            "hello-world",
            "json-utils",
            "system-info",
            "unity-helpers",
            "web-search",
        ];
        let expected = member(&recorded, "bundled")
            .and_then(Value::as_array)
            .unwrap();
        for (name, expected) in names.iter().zip(expected) {
            let found = tools(&importer, &format!("{}/{name}/index.ts", shipped_dir())).await;
            let actual: Vec<String> = found
                .iter()
                .map(|t| {
                    format!(
                        "skill_{name}_{} {} {}",
                        t.name(),
                        t.description(),
                        stringify(&Value::from(t.input_schema())).unwrap()
                    )
                })
                .collect();
            let expected: Vec<String> = expected
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    format!(
                        "{} {} {}",
                        text(member(t, "name").unwrap()),
                        text(member(t, "description").unwrap()),
                        stringify(member(t, "inputSchema").unwrap()).unwrap()
                    )
                })
                .collect();
            assert_eq!(actual, expected, "{name}");
        }
        assert_eq!(helper.pid(), None);
    })
    .unwrap();
}

/// A loader that asks for a shipped skill finds its entry file in the shipped folder.
#[test]
fn a_shipped_folder_has_its_entry_files() {
    for name in ["file-utils", "hello-world", "web-search"] {
        let entry = format!("{}/{name}/index.ts", shipped_dir());
        assert!(std::path::Path::new(&entry).is_file(), "{entry}");
    }
}

#[test]
fn the_helper_starts_with_the_first_thing_it_is_needed_for() {
    let temp = TempDir::new("node1-lazy");
    let entry = temp.write("skill/index.js", "export default [];");
    sb_rt::run(async move {
        let helper = helper();
        let importer = importer(&helper, &temp.dir("bundled"));
        let _speech = NodeSttModules::new(helper.clone());
        assert_eq!(helper.pid(), None);
        tools(&importer, &entry).await;
        assert!(helper.pid().is_some());
    })
    .unwrap();
}

const DYING: &str = r#"
const tool = (name, execute) => ({ name, description: name, inputSchema: {}, execute });
export default [
  tool("die", async () => process.exit(1)),
  tool("live", async () => ({ content: "alive" })),
];
"#;

#[test]
fn a_helper_that_ends_during_a_call_fails_the_call_and_the_next_one_holds_the_tools() {
    let temp = TempDir::new("node1-dies");
    let entry = temp.write("skill/index.js", DYING);
    sb_rt::run(async move {
        let helper = helper();
        let importer = importer(&helper, &temp.dir("bundled"));
        let found = tools(&importer, &entry).await;
        let first = helper.pid();
        assert_eq!(call(&found[0]).await, format!("error: {LOST_MESSAGE}"));
        let until = Instant::now();
        loop {
            let answer = call(&found[1]).await;
            if answer == "alive" {
                break;
            }
            assert_eq!(answer, format!("error: {LOST_MESSAGE}"));
            assert!(until.elapsed().as_secs() < 60);
            tick().await;
        }
        assert_ne!(helper.pid(), first);
    })
    .unwrap();
}

const READING: &str = r#"
const atLoad = process.env.DEMO_KEY;
const tool = (name, execute) => ({ name, description: name, inputSchema: {}, execute });
export default [
  tool("die", async () => process.exit(1)),
  tool("env", async () => ({ content: `${atLoad} ${process.env.DEMO_KEY}` })),
];
"#;

/// The next helper imports a module in the environment it was first imported in, and runs its
/// tools in today's.
#[test]
fn the_environment_is_there_again_in_the_next_helper() {
    let temp = TempDir::new("node1-env");
    let entry = temp.write("skill/index.js", READING);
    sb_rt::run(async move {
        let env = ProcessEnv::from_process();
        env.set("DEMO_KEY", "first");
        let host = EnvHost::system(env.clone());
        let importer = NodeToolModuleImporter::new(helper(), &temp.dir("bundled"), host);
        let found = tools(&importer, &entry).await;
        env.set("DEMO_KEY", "second");
        assert_eq!(call(&found[1]).await, "first second");
        assert_eq!(call(&found[0]).await, format!("error: {LOST_MESSAGE}"));
        let until = Instant::now();
        let answer = loop {
            let answer = call(&found[1]).await;
            if answer != format!("error: {LOST_MESSAGE}") {
                break answer;
            }
            assert!(until.elapsed().as_secs() < 60);
            tick().await;
        };
        assert_eq!(answer, "first second");
    })
    .unwrap();
}

#[test]
fn a_dropped_import_is_let_go_of() {
    let temp = TempDir::new("node1-drop");
    let entry = temp.write("skill/index.js", DYING);
    sb_rt::run(async move {
        let helper = helper();
        let importer = importer(&helper, &temp.dir("bundled"));
        let first = tools(&importer, &entry).await;
        let second = tools(&importer, &entry).await;
        assert_eq!(helper.setup_len(), 2);
        drop(first);
        assert_eq!(helper.setup_len(), 1);
        assert_eq!(call(&second[1]).await, "alive");
        drop(second);
        assert_eq!(helper.setup_len(), 0);
    })
    .unwrap();
}

/// Stand-ins of the test's own, beside a copy of the helper's script.
fn speech(temp: &TempDir, pipeline: &str, samples: &str) -> Helper {
    temp.write(
        "node_modules/@huggingface/transformers/package.json",
        r#"{"type":"module","main":"index.js"}"#,
    );
    temp.write(
        "node_modules/@huggingface/transformers/index.js",
        &format!("export const env = {{}};\nexport const pipeline = async () => {pipeline};\n"),
    );
    temp.write(
        "node_modules/wavefile/package.json",
        r#"{"type":"module","main":"index.js"}"#,
    );
    temp.write(
        "node_modules/wavefile/index.js",
        &format!(
            "export class WaveFile {{ toBitDepth() {{}} toSampleRate() {{}} getSamples() {{ return {samples}; }} }}\n"
        ),
    );
    let script = std::fs::read_to_string(helper_spec().script).unwrap();
    temp.write("host.mjs", &script);
    Helper::new(HelperSpec {
        script: temp.at("host.mjs"),
        ..helper_spec()
    })
}

#[test]
fn a_helper_that_ends_during_a_transcription_fails_it_and_the_next_one_loads_again() {
    let temp = TempDir::new("node1-stt-dies");
    let marker = temp.at("died");
    let pipeline = format!(
        "async () => {{ const fs = await import('node:fs'); \
         if (!fs.existsSync({marker:?})) {{ fs.writeFileSync({marker:?}, ''); process.exit(1); }} \
         return {{ text: 'back' }}; }}"
    );
    let helper = speech(&temp, &pipeline, "new Float32Array([1])");
    sb_rt::run(async move {
        let modules = NodeSttModules::new(helper.clone());
        let transformers = modules.import_transformers().await.unwrap();
        let loaded = transformers.pipeline("t", "m").await.unwrap();
        let failed = loaded.run(Samples::F32(vec![1.0])).await.unwrap_err();
        assert_eq!(failed.to_string(), LOST_MESSAGE);
        let until = Instant::now();
        let heard = loop {
            match loaded.run(Samples::F32(vec![1.0])).await {
                Ok(heard) => break heard,
                Err(e) => assert_eq!(e.to_string(), LOST_MESSAGE),
            }
            assert!(until.elapsed().as_secs() < 60);
            tick().await;
        };
        assert_eq!(stringify(&heard).unwrap(), r#"{"text":"back"}"#);
    })
    .unwrap();
}

/// `cargo test --release -p sb-nodehost --test w10_node1_lifecycle_test minute -- --nocapture`
#[test]
fn a_minute_of_audio_crosses_the_pipe() {
    let temp = TempDir::new("node1-minute");
    let helper = speech(
        &temp,
        "async (samples) => ({ text: String(samples.length) })",
        "Float64Array.from({ length: 960000 }, (_, i) => Math.sin(i / 50))",
    );
    sb_rt::run(async move {
        let modules = NodeSttModules::new(helper.clone());
        let transformers = modules.import_transformers().await.unwrap();
        let ctor = modules.import_wavefile().await.unwrap().unwrap();
        let loaded = transformers.pipeline("t", "m").await.unwrap();
        let audio = vec![0_u8; 960_000 * 2 + 44];
        let start = Instant::now();
        let mut wave = ctor.open(&audio).unwrap();
        wave.to_bit_depth("32f").unwrap();
        wave.to_sample_rate(16000.0).unwrap();
        let sb_speech::core::local_stt_engine::WaveSamples::One(samples) =
            wave.get_samples().unwrap()
        else {
            panic!("one channel");
        };
        let heard = loaded.run(samples).await.unwrap();
        println!("a minute of audio, there and back: {:?}", start.elapsed());
        assert_eq!(stringify(&heard).unwrap(), r#"{"text":"960000"}"#);
    })
    .unwrap();
}

const PRINTING: &str = r#"
import { fstatSync } from "node:fs";
console.log("out of the skill");
console.error("err of the skill");
const own = fstatSync(1);
export default [{ name: "p", description: "p", inputSchema: {}, execute: async () => ({ content: `${own.dev}:${own.ino}` }) }];
"#;

/// The part of the next test that runs in a process of its own, whose streams are read.
#[test]
fn printing_child() {
    let Ok(entry) = std::env::var("SB_NODE1_PRINT") else {
        return;
    };
    sb_rt::run(async move {
        let temp = TempDir::new("node1-print-child");
        let helper = helper();
        let importer = importer(&helper, &temp.dir("bundled"));
        let found = tools(&importer, &entry).await;
        // The streams' device and inode tell them apart on Unix. Windows gives a pipe no number
        // of its own; what comes out is checked there by the next test.
        #[cfg(unix)]
        {
            let ours = std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned().unwrap());
            let ours = ours.metadata().unwrap();
            let theirs = call(&found[0]).await;
            assert_ne!(theirs, format!("{}:{}", ours.dev(), ours.ino()));
        }
        #[cfg(windows)]
        call(&found[0]).await;
        helper.stop();
    })
    .unwrap();
}

/// The helper has streams of its own, and what its modules print still comes out of this
/// process's.
#[test]
fn what_a_skill_prints_comes_out_of_this_process() {
    let temp = TempDir::new("node1-print");
    let entry = temp.write("skill/index.js", PRINTING);
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "printing_child", "--nocapture"])
        .env("SB_NODE1_PRINT", entry)
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert!(text(&run.stdout).contains("out of the skill\n"));
    assert!(text(&run.stderr).contains("err of the skill\n"));
}
