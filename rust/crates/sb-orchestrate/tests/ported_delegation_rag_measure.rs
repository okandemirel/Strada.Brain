//! `agents/multi/delegation/delegation-rag-measure.test.ts`: what `ragPipeline` adds to a
//! delegated run. The real manager, orchestrator, runner and file tools; the model is scripted and
//! metered, with the original's token caps.
//!
//! One stand-in: the retrieval crate is no dependency of this one, so the indexed pipeline is
//! [`Index`], over the original's word-count embedder. The original's live mode
//! (`RAG_LIVE_MEASURE`) is a measurement against a real provider and is not ported.
#![allow(clippy::unwrap_used)]

mod delt1_runs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::{Call, Model, Rig, Say, delegate, logged, read_only};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::rag::traits::{IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{
    BaseChunk, ChunkBody, ChunkKind, CodeFields, ContextBudget, IndexingStats, SearchOptions,
    SearchResult,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::file_read::FileReadTool;
use sb_tools::agents::tools::search::{GlobSearchTool, GrepSearchTool, ListDirectoryTool};

const RUN_INPUT_CAP: f64 = 300_000.0;
const TOTAL_INPUT_CAP: f64 = 2_000_000.0;
const TOTAL_OUTPUT_CAP: f64 = 100_000.0;

// The invented project: an orchard with bee hives. Three facts are planted, each next to a decoy a
// careless reader would report instead.
const PLANTED: [(&str, &str); 5] = [
    (
        "Assets/Scripts/Hives/HiveRules.cs",
        r#"namespace Orchard.Hives
{
    public static class HiveRules
    {
        // How many hives one plot may hold at once.
        public const int MaxHivesPerPlot = 5;
        // How many hives may be founded over a whole season, across all plots.
        public const int MaxHivesPerSeason = 12;
    }
}
"#,
    ),
    (
        "Assets/Scripts/Hives/PlotPlanner.cs",
        r#"using System.Collections.Generic;

namespace Orchard.Hives
{
    public sealed class PlotPlanner
    {
        private readonly Dictionary<int, int> _hivesByPlot = new Dictionary<int, int>();
        private int _foundedThisSeason;

        public bool TryPlaceHive(int plotId)
        {
            _hivesByPlot.TryGetValue(plotId, out var count);
            if (count >= HiveRules.MaxHivesPerPlot) return false;
            _hivesByPlot[plotId] = count + 1;
            return true;
        }

        public bool CanFoundHive()
        {
            return _foundedThisSeason < HiveRules.MaxHivesPerSeason;
        }

        public void FoundHive() { _foundedThisSeason++; }
    }
}
"#,
    ),
    (
        "Assets/Scripts/Production/HoneyPress.cs",
        r#"namespace Orchard.Production
{
    public sealed class HoneyPress
    {
        // Units of nectar that make one jar of honey.
        public const float NectarPerJar = 3.5f;
        // Units of wax left over per jar, sold separately.
        public const float WaxPerJar = 0.25f;

        public int Render(float nectar)
        {
            return (int)(nectar / NectarPerJar);
        }

        public float Wax(int jars) { return jars * WaxPerJar; }
    }
}
"#,
    ),
    (
        "Assets/Scripts/Weather/FrostWatcher.cs",
        r#"namespace Orchard.Weather
{
    public sealed class FrostWatcher
    {
        private readonly BloomState _bloom;
        public FrostWatcher(BloomState bloom) { _bloom = bloom; }

        public void OnFrost()
        {
            _bloom.pollenYieldMultiplier = 0.5f;
        }

        public void OnThaw()
        {
            _bloom.pollenYieldMultiplier = 1f;
        }
    }
}
"#,
    ),
    (
        "Assets/Scripts/Weather/BloomState.cs",
        r#"namespace Orchard.Weather
{
    public sealed class BloomState
    {
        public float pollenYieldMultiplier = 1f;
        public float petalDropRate = 0.1f;
    }
}
"#,
    ),
];

/// Plausible systems with no planted fact, so the project is not three files.
fn filler_files() -> Vec<(String, String)> {
    let areas = [
        "Irrigation",
        "Market",
        "Workers",
        "Seasons",
        "Storage",
        "Pests",
        "Soil",
        "Ledger",
    ];
    let mut files = Vec::new();
    for (a, area) in areas.iter().enumerate() {
        for i in 0..3 {
            let name = format!("{area}System{i}");
            let capacity = (a + 2) * (i + 3);
            let rate = sb_js::number::number_to_string((a + 1) as f64 * 0.5 + i as f64);
            files.push((
                format!("Assets/Scripts/{area}/{name}.cs"),
                format!(
                    "namespace Orchard.{area}
{{
    public sealed class {name}
    {{
        public const int Capacity = {capacity};
        private float _level;

        public void Tick(float dt)
        {{
            _level += dt * {rate};
            if (_level > Capacity) _level = Capacity;
        }}

        public float Level => _level;

        public bool IsSaturated() {{ return _level >= Capacity; }}
    }}
}}
"
                ),
            ));
        }
    }
    files
}

#[derive(Clone, Copy)]
struct MeasureTask {
    id: &'static str,
    prompt: &'static str,
    /// What the answer must name, all of it.
    expect: &'static [&'static str],
    /// For the scripted model: the grep it runs, and the text that proves it found the fact.
    grep: &'static str,
    evidence: &'static str,
    /// The planted file the scripted model opens when the context already points at it.
    file: &'static str,
    answer: &'static str,
}

const TASKS: [MeasureTask; 3] = [
    MeasureTask {
        id: "hive-limit",
        prompt: "In this Unity project, what is the maximum number of hives a single plot may hold, and which method enforces that limit? Reply with the number and the method name.",
        expect: &[r"\b5\b", "TryPlaceHive"],
        grep: "MaxHivesPerPlot",
        evidence: "MaxHivesPerPlot = 5",
        file: "Assets/Scripts/Hives/HiveRules.cs",
        answer: "A plot holds at most 5 hives; PlotPlanner.TryPlaceHive enforces it.",
    },
    MeasureTask {
        id: "honey-ratio",
        prompt: "In this Unity project, which method turns nectar into jars of honey, and how many units of nectar make one jar? Reply with the method name and the number.",
        expect: &["Render", r"3\.5"],
        grep: "NectarPerJar",
        evidence: "NectarPerJar = 3.5f",
        file: "Assets/Scripts/Production/HoneyPress.cs",
        answer: "HoneyPress.Render divides nectar by NectarPerJar, 3.5 units per jar.",
    },
    MeasureTask {
        id: "frost-pollen",
        prompt: "In this Unity project, when frost hits, which class and method lower the pollen yield, and which field holds the multiplier? Reply with the class, the method and the field.",
        expect: &["FrostWatcher", "OnFrost", "pollenYieldMultiplier"],
        grep: "pollenYieldMultiplier",
        evidence: "pollenYieldMultiplier = 0.5f",
        file: "Assets/Scripts/Weather/FrostWatcher.cs",
        answer: "FrostWatcher.OnFrost sets BloomState.pollenYieldMultiplier to 0.5.",
    },
];

/// The whole-word test `\b5\b` makes; every other expectation is a plain substring.
fn names(answer: &str, expected: &str) -> bool {
    match expected {
        r"\b5\b" => answer
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|word| word == "5"),
        r"3\.5" => answer.contains("3.5"),
        other => answer.contains(other),
    }
}

// ─── the indexed pipeline ────────────────────────────────────────────────────

/// Gate-mode embedder: one dimension per domain word, so a task's question lands on its file.
fn embed(text: &str) -> Vec<f64> {
    let lower = sb_js::to_lower_case(text);
    [
        "hive", "plot", "nectar", "honey", "jar", "press", "render", "frost", "pollen", "bloom",
        "yield", "wax", "season",
    ]
    .iter()
    .map(|word| lower.matches(word).count() as f64)
    .chain([0.1])
    .collect()
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f64>();
    dot(a, b) / (dot(a, a).sqrt() * dot(b, b).sqrt())
}

/// One class chunk per file.
struct Index(Vec<(String, String, String)>);

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Index {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        self.get_stats()
    }
    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let options = options.unwrap_or_default();
        let query = embed(&query.to_string_lossy());
        let mut found: Vec<SearchResult> = self
            .0
            .iter()
            .map(|(path, symbol, content)| {
                let score = cosine(&query, &embed(content));
                SearchResult {
                    chunk: sb_contracts::rag::types::Chunk {
                        base: BaseChunk {
                            id: path.clone(),
                            content: JsString::from(content.as_str()),
                            content_hash: symbol.clone(),
                            file_content_hash: None,
                            file_path: path.clone(),
                            indexed_at: 0.0,
                            embedding: None,
                            read_from: Object::new(),
                        },
                        body: ChunkBody::Code(CodeFields {
                            kind: ChunkKind::from("class"),
                            start_line: 1.0,
                            end_line: content.lines().count() as f64,
                            symbol: Some(JsString::from(symbol.as_str())),
                            parent_symbol: None,
                            namespace: None,
                            language: "csharp".to_owned(),
                            access_modifier: None,
                            type_parameters: None,
                        }),
                    },
                    vector_score: score,
                    rerank_score: None,
                    final_score: score,
                    matched_keywords: None,
                    match_explanation: None,
                }
            })
            .filter(|r| r.final_score >= options.min_score.unwrap_or(0.0))
            .collect();
        found.sort_by(|a, b| b.final_score.total_cmp(&a.final_score));
        found.truncate(options.top_k.map_or(usize::MAX, |k| k as usize));
        Ok(found)
    }
    /// The heading of the original's formatter, over the paths it is handed.
    fn format_context(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        let sections: Vec<String> = results
            .iter()
            .map(|r| {
                let ChunkBody::Code(code) = &r.chunk.body else {
                    return String::new();
                };
                format!(
                    "### class · {} ({}:{}-{}) [score: {:.3}]\n```csharp\n{}\n```",
                    code.symbol.as_ref().unwrap().to_string_lossy(),
                    r.chunk.base.file_path,
                    code.start_line,
                    code.end_line,
                    r.final_score,
                    r.chunk.base.content.to_string_lossy()
                )
            })
            .collect();
        Ok(JsString::from(sections.join("\n\n").as_str()))
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        Ok(IndexingStats {
            total_files: self.0.len() as f64,
            total_chunks: self.0.len() as f64,
            indexed_at: 0.0,
            duration_ms: 0.0,
            changed_files: 0.0,
            errors: Vec::new(),
        })
    }
}

// ─── the runs ────────────────────────────────────────────────────────────────

/// On the real clock: `grep_search` bounds its matching by one, which virtual time would leap.
fn run(test: impl AsyncFnOnce() + 'static) {
    logged();
    sb_rt::run(test()).unwrap();
}

/// The pipeline with its searches counted: only what context injection is handed.
struct Counted(Rc<Index>, Rc<Cell<usize>>);

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Counted {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_file(&self, path: &str, content: &str) -> Result<f64, AppError> {
        self.0.index_file(path, content).await
    }
    async fn remove_file(&self, path: &str) -> Result<(), AppError> {
        self.0.remove_file(path).await
    }
    async fn index_project(
        &self,
        path: &str,
        options: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        self.0.index_project(path, options).await
    }
    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        self.1.set(self.1.get() + 1);
        self.0.search(query, options).await
    }
    fn format_context(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        self.0.format_context(results, budget)
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        self.0.get_stats()
    }
}

/// A parent tool whose calls are named.
struct Named(Rc<dyn ITool>, Rc<RefCell<Vec<String>>>);

#[async_trait::async_trait(?Send)]
impl IToolBase for Named {
    fn name(&self) -> String {
        self.0.name()
    }
    fn description(&self) -> String {
        self.0.description()
    }
    fn input_schema(&self) -> Object {
        self.0.input_schema()
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.1.borrow_mut().push(self.0.name());
        self.0.execute(input, context).await
    }
}

impl ITool for Named {}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Arm {
    Tools,
    Rag,
}

/// cap: stopped at a token cap; provider: a provider call failed and no right answer came back.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Ok,
    Wrong,
    Cap,
    Provider,
    Error,
}

struct Row {
    status: Status,
    correct: bool,
    provider_calls: usize,
    provider_failures: usize,
    worker_calls: usize,
    rag_searches: usize,
    /// Characters of retrieved code in the first worker call's system prompt.
    first_system_chars: usize,
    tools_used: Vec<String>,
}

/// What the scripted model does at a call that no cap stopped.
type Behaviour = Rc<dyn Fn(&Call, usize) -> Say>;

/// Answers once a tool showed it the fact; opens the file when the code context already shows it
/// (the runner does not accept an answer from a delegate that used no tool); greps for it
/// otherwise.
fn script_for(task: MeasureTask) -> Behaviour {
    Rc::new(move |call, _| {
        if call.transcript().contains(task.evidence) {
            Say::Text(task.answer)
        } else if call.system.contains(task.evidence) {
            Say::Tool("file_read", format!(r#"{{"path":"{}"}}"#, task.file))
        } else {
            Say::Tool(
                "grep_search",
                format!(r#"{{"pattern":"{}","file_pattern":"**/*.cs"}}"#, task.grep),
            )
        }
    })
}

#[derive(Default)]
struct Meter {
    run_input: Cell<f64>,
    total_input: Cell<f64>,
    total_output: Cell<f64>,
    cap_hit: Cell<bool>,
    failures: Cell<usize>,
}

/// The project on disk and its index.
struct Orchard {
    rig: Rig,
    index: Rc<Index>,
    meter: Rc<Meter>,
}

impl Orchard {
    fn new() -> Self {
        let rig = Rig::new("orchard");
        let project = rig.path("orchard");
        let files: Vec<(String, String)> = PLANTED
            .iter()
            .map(|(rel, body)| ((*rel).to_owned(), (*body).to_owned()))
            .chain(filler_files())
            .collect();
        let mut chunks = Vec::new();
        for (rel, body) in files {
            let path = std::path::Path::new(&project).join(&rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &body).unwrap();
            let symbol = path.file_stem().unwrap().to_string_lossy().into_owned();
            chunks.push((path.to_string_lossy().into_owned(), symbol, body));
        }
        Orchard {
            rig,
            index: Rc::new(Index(chunks)),
            meter: Rc::default(),
        }
    }

    async fn run_arm(
        &self,
        arm: Arm,
        task: MeasureTask,
        behaviour: Behaviour,
        run_cap: f64,
    ) -> Row {
        let meter = self.meter.clone();
        meter.run_input.set(0.0);
        meter.cap_hit.set(false);
        meter.failures.set(0);
        let counting = meter.clone();
        let model = Model::named("opencode", move |call, made| {
            if counting.run_input.get() >= run_cap
                || counting.total_input.get() >= TOTAL_INPUT_CAP
                || counting.total_output.get() >= TOTAL_OUTPUT_CAP
            {
                counting.cap_hit.set(true);
                return Say::Fail("measurement token cap reached");
            }
            let say = if call.tools.is_empty() {
                Say::Text("OK")
            } else {
                behaviour(call, made)
            };
            if matches!(say, Say::Fail(_)) {
                counting.failures.set(counting.failures.get() + 1);
            } else {
                let (input, output) = call.usage;
                counting.run_input.set(counting.run_input.get() + input);
                counting.total_input.set(counting.total_input.get() + input);
                counting
                    .total_output
                    .set(counting.total_output.get() + output);
            }
            say
        });
        model.set_usage(|call| {
            let chars =
                call.system.encode_utf16().count() + call.transcript().encode_utf16().count();
            (chars.div_ceil(4) as f64, 20.0)
        });

        let used: Rc<RefCell<Vec<String>>> = Rc::default();
        // Code search is a parent tool, so BOTH arms inherit it. It gets the uncounted pipeline.
        let tools: Vec<Rc<dyn ITool>> = vec![
            Rc::new(FileReadTool),
            Rc::new(GrepSearchTool::default()),
            Rc::new(GlobSearchTool),
            Rc::new(ListDirectoryTool),
            Rc::new(CodeSearchTool::new(self.index.clone())),
        ];
        let searches: Rc<Cell<usize>> = Rc::default();
        let mut setup = self.rig.setup("orchard", &model);
        setup.types = delt1_runs::types("code_review", 12.0);
        setup.metadata = Rc::new(RefCell::new(read_only(&[
            "file_read",
            "grep_search",
            "glob_search",
            "list_directory",
            "code_search",
        ])));
        setup.parent_tools = tools
            .into_iter()
            .map(|tool| Rc::new(Named(tool, used.clone())) as Rc<dyn ITool>)
            .collect();
        setup.read_only = true;
        setup.api_key_of = "opencode";
        if arm == Arm::Rag {
            setup.rag = Some(Rc::new(Counted(self.index.clone(), searches.clone())));
        }
        let manager = self.rig.manager(setup);

        let outcome = delegate(&manager, task.prompt).await;

        let calls = model.calls.borrow();
        let worker: Vec<&Rc<Call>> = calls.iter().filter(|c| !c.tools.is_empty()).collect();
        let correct = outcome.as_ref().is_ok_and(|done| {
            let answer = done.content.to_string_lossy();
            task.expect.iter().all(|expected| names(&answer, expected))
        });
        let failures = meter.failures.get();
        let status = if meter.cap_hit.get() {
            Status::Cap
        } else if correct {
            Status::Ok
        } else if failures > 0 {
            Status::Provider
        } else if outcome.is_err() {
            Status::Error
        } else {
            Status::Wrong
        };
        let first = worker.first().map_or("", |c| c.system.as_str());
        Row {
            status,
            correct,
            provider_calls: calls.len(),
            provider_failures: failures,
            worker_calls: worker.len(),
            rag_searches: searches.get(),
            first_system_chars: first
                .split_once("re-retrieval:rag:start")
                .map_or(0, |(_, rest)| {
                    sb_js::len16("re-retrieval:rag:start") + rest.encode_utf16().count()
                }),
            tools_used: used.borrow().clone(),
        }
    }
}

#[test]
fn the_tools_arm_finds_the_fact_with_its_tools_no_code_context_is_in_its_prompt() {
    run(async || {
        let orchard = Orchard::new();
        let task = TASKS[0];
        let row = orchard
            .run_arm(Arm::Tools, task, script_for(task), RUN_INPUT_CAP)
            .await;
        assert_eq!(row.status, Status::Ok);
        assert_eq!(row.rag_searches, 0);
        assert_eq!(row.first_system_chars, 0);
        assert!(row.tools_used.iter().any(|t| t == "grep_search"));
        assert!(row.worker_calls >= 2);
    });
}

#[test]
fn the_rag_arm_searches_once_and_the_retrieved_code_rides_on_the_worker_call() {
    run(async || {
        let orchard = Orchard::new();
        let task = TASKS[0];
        let row = orchard
            .run_arm(Arm::Rag, task, script_for(task), RUN_INPUT_CAP)
            .await;
        assert_eq!(row.rag_searches, 1);
        assert!(row.first_system_chars > 0);
        assert_eq!(row.tools_used, ["file_read"]);
        assert_eq!(row.status, Status::Ok);
    });
}

#[test]
fn a_run_that_reaches_the_token_cap_is_stopped_and_reported_as_cap_not_as_an_answer() {
    run(async || {
        let orchard = Orchard::new();
        // A model that never stops searching.
        let listing: Behaviour =
            Rc::new(|_, _| Say::Tool("list_directory", r#"{"path":"."}"#.to_owned()));
        let row = orchard.run_arm(Arm::Tools, TASKS[1], listing, 1.0).await;
        assert_eq!(row.status, Status::Cap);
        assert!(!row.correct);
        assert_eq!(row.provider_calls, 1);
    });
}

#[test]
fn a_refused_provider_a_429_is_reported_as_provider_never_as_a_wrong_answer() {
    run(async || {
        let orchard = Orchard::new();
        let refused: Behaviour = Rc::new(|_, _| Say::Fail("Free usage limit reached"));
        let row = orchard
            .run_arm(Arm::Tools, TASKS[2], refused, RUN_INPUT_CAP)
            .await;
        assert_eq!(row.status, Status::Provider);
        assert!(row.provider_failures > 0);
        assert_eq!(row.provider_calls, 0);
    });
}

#[test]
fn every_task_in_both_arms_within_the_caps() {
    run(async || {
        let orchard = Orchard::new();
        let mut matrix = Vec::new();
        for task in TASKS {
            for arm in [Arm::Tools, Arm::Rag] {
                let row = orchard
                    .run_arm(arm, task, script_for(task), RUN_INPUT_CAP)
                    .await;
                matrix.push((arm, task.id, row));
            }
        }
        assert_eq!(matrix.len(), TASKS.len() * 2);
        for (arm, id, row) in &matrix {
            assert_eq!(row.status, Status::Ok, "{arm:?}:{id}");
            if *arm == Arm::Rag {
                assert!(row.rag_searches == 1 && row.first_system_chars > 0, "{id}");
            } else {
                assert!(row.rag_searches == 0 && row.first_system_chars == 0, "{id}");
            }
        }
    });
}
