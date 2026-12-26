//! Runs the W4-RET2 cases on the port, as `fixtures/sb-retrieval/W4-RET2/world.ts` and
//! `record-pure.ts` run them on the original.

#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

pub mod world;

use std::rc::Rc;

use sb_config::config::config::validate_config;
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::EmbeddingProvider;
use sb_contracts::AppError;
use sb_contracts::rag::docs::doc_rag_interface::{DocSourceType, PackageRoot};
use sb_contracts::rag::types::{
    Chunk, ContextBudget, FormattedContext, SearchResult, TruncationStrategy, VectorSearchHit,
};
use sb_contracts::types::index::ValidationResult;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_replay::{Outcome, object, to_number};
use sb_retrieval::rag::chunk_json::{chunk_from_value, chunk_to_value};
use sb_retrieval::rag::docs::composite_rag_pipeline::CompositeRAGPipeline;
use sb_retrieval::rag::docs::doc_chunker::{chunk_csharp_example, chunk_markdown, chunk_xml_docs};
use sb_retrieval::rag::docs::framework_reranker::rerank_with_framework_priority;
use sb_retrieval::rag::embeddings::embedding_cache_codec::{
    CodecError, EmbeddingCacheEntry, EmbeddingCachePayload, decode_embedding_cache,
    encode_embedding_cache,
};
use sb_retrieval::rag::embeddings::hash_embeddings::{HashEmbeddingOptions, HashEmbeddingProvider};
use sb_retrieval::rag::rag_pipeline::{CodeStore, RAGPipeline, RAGPipelineConfig};

pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
        .filter(|x| !matches!(x, Value::Undefined) && !is_undefined(x))
}

fn is_undefined(v: &Value) -> bool {
    matches!(v.get("$js"), Some(Value::String(what)) if *what == *"undefined")
}

pub fn str_of(v: &Value, key: &str) -> Option<String> {
    get(v, key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub fn num_of(v: &Value, key: &str) -> Option<f64> {
    get(v, key).map(to_number)
}

pub fn list(v: Option<&Value>) -> Vec<Value> {
    v.and_then(Value::as_array)
        .map(|a| a.to_vec())
        .unwrap_or_default()
}

pub fn js(v: &Value) -> JsString {
    v.as_str().expect("a string").clone()
}

pub fn string(v: &Value) -> String {
    js(v).to_string_lossy()
}

pub fn text(s: &str) -> Value {
    Value::String(s.into())
}

pub fn num(n: f64) -> Value {
    Value::Number(n)
}

pub fn arr(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

pub fn numbers(items: &[f64]) -> Value {
    arr(items.iter().map(|&n| Value::Number(n)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

pub fn error(name: &str, message: &str) -> Outcome {
    Outcome::Err {
        name: name.to_owned(),
        message: message.to_owned(),
    }
}

pub fn app_error(e: &AppError) -> Outcome {
    error(&e.name, &e.message)
}

fn payload(input: &Value) -> EmbeddingCachePayload {
    EmbeddingCachePayload {
        provider_name: string(input.get("providerName").unwrap()),
        dimensions: num_of(input, "dimensions").unwrap(),
        entries: list(input.get("entries"))
            .iter()
            .map(|e| EmbeddingCacheEntry {
                key: string(e.get("key").unwrap()),
                embedding: list(e.get("embedding")).iter().map(to_number).collect(),
            })
            .collect(),
    }
}

fn package(v: &Value) -> PackageRoot {
    PackageRoot {
        name: str_of(v, "name").unwrap(),
        path: str_of(v, "path").unwrap(),
        version: str_of(v, "version").unwrap(),
    }
}

fn stamped<C: Into<Chunk>>(chunks: impl IntoIterator<Item = C>) -> Value {
    arr(chunks.into_iter().map(|c| {
        let mut value = chunk_to_value(&c.into()).as_object().unwrap().clone();
        value.insert("indexedAt", text("<t>"));
        text(&stringify(&Value::Object(value)).unwrap())
    }))
}

pub fn result_of(v: &Value) -> SearchResult {
    SearchResult {
        chunk: chunk_from_value(v.get("chunk").unwrap()),
        vector_score: num_of(v, "vectorScore").unwrap(),
        rerank_score: None,
        final_score: num_of(v, "finalScore").unwrap(),
        matched_keywords: None,
        match_explanation: None,
    }
}

pub fn budget_of(v: Option<&Value>) -> Option<ContextBudget> {
    let v = v.filter(|v| v.as_object().is_some() && v.get("$js").is_none())?;
    Some(ContextBudget {
        max_tokens: num_of(v, "maxTokens").unwrap(),
        truncation_strategy: TruncationStrategy::parse(&str_of(v, "truncationStrategy").unwrap())
            .unwrap(),
        context_lines: num_of(v, "contextLines").unwrap(),
        reserve_tokens: None,
    })
}

fn formatted(out: FormattedContext) -> Value {
    object([
        ("text", Value::String(out.text)),
        (
            "included",
            arr(out.included.iter().map(|r| {
                arr([
                    text(&r.chunk.base.id),
                    Value::String(r.chunk.base.content.clone()),
                ])
            })),
        ),
        (
            "dropped",
            arr(out.dropped.iter().map(|r| text(&r.chunk.base.id))),
        ),
    ])
}

fn code_pipeline(input: &Value) -> RAGPipeline {
    RAGPipeline::new(
        Rc::new(world::Nothing),
        CodeStore::Other(Rc::new(world::Nothing)),
        RAGPipelineConfig {
            use_hnsw: Some(false),
            context_max_tokens: num_of(input, "contextMaxTokens"),
            ..RAGPipelineConfig::default()
        },
    )
}

pub fn config_of(input: &Value) -> Config {
    let mut raw = Object::new();
    raw.insert("anthropicApiKey", "placeholder");
    raw.insert("unityProjectPath", "/test/project");
    let ValidationResult::Valid { value: mut config } =
        validate_config(&Value::Object(raw)).unwrap()
    else {
        panic!("the base configuration is not valid");
    };
    let key = |name: &str| str_of(input, name);
    config.anthropic_api_key = key("anthropicApiKey");
    config.openai_api_key = key("openaiApiKey");
    config.deepseek_api_key = key("deepseekApiKey");
    config.qwen_api_key = key("qwenApiKey");
    config.kimi_api_key = key("kimiApiKey");
    config.minimax_api_key = key("minimaxApiKey");
    config.groq_api_key = key("groqApiKey");
    config.mistral_api_key = key("mistralApiKey");
    config.together_api_key = key("togetherApiKey");
    config.fireworks_api_key = key("fireworksApiKey");
    config.gemini_api_key = key("geminiApiKey");
    config.opencode_api_key = None;
    config.opencode2_api_key = None;
    config.opencode3_api_key = None;
    config.openrouter_api_key = None;
    config.provider_chain = key("providerChain");
    let rag = input.get("rag").unwrap();
    config.rag.provider = EmbeddingProvider::parse(&str_of(rag, "provider").unwrap()).unwrap();
    config.rag.model = str_of(rag, "model");
    config.rag.base_url = str_of(rag, "baseUrl");
    config.rag.dimensions = num_of(rag, "dimensions");
    config
}

/// The synchronous operations.
pub fn pure(op: &str, input: &Value) -> Option<Outcome> {
    let ok = |value| Some(Outcome::Ok(value));
    match op {
        "encodeCache" => Some(match encode_embedding_cache(&payload(input)) {
            Ok(bytes) => Outcome::Ok(text(&hex(&bytes))),
            Err(e @ (CodecError::OutOfRange(_) | CodecError::Size(_))) => {
                error("RangeError", &e.to_string())
            }
            Err(e) => error("Error", &e.to_string()),
        }),
        "decodeCache" => {
            let decoded = decode_embedding_cache(&unhex(&str_of(input, "hex").unwrap()));
            ok(decoded.map_or(Value::Null, |p| {
                object([
                    ("providerName", text(&p.provider_name)),
                    ("dimensions", num(p.dimensions)),
                    (
                        "entries",
                        arr(p.entries.iter().map(|e| {
                            object([("key", text(&e.key)), ("embedding", numbers(&e.embedding))])
                        })),
                    ),
                ])
            }))
        }
        "hashEmbed" => {
            let provider = HashEmbeddingProvider::new(HashEmbeddingOptions {
                dimensions: num_of(input.get("options").unwrap(), "dimensions"),
            });
            let texts: Vec<JsString> = list(input.get("texts")).iter().map(js).collect();
            Some(match provider.embed_now(&texts) {
                Ok(batch) => Outcome::Ok(object([
                    (
                        "dimensions",
                        num(sb_contracts::rag::traits::IEmbeddingProvider::dimensions(
                            &provider,
                        )),
                    ),
                    (
                        "embeddings",
                        arr(batch.embeddings.iter().map(|v| numbers(v))),
                    ),
                    ("total", num(batch.usage.total_tokens)),
                ])),
                Err(e) => app_error(&e),
            })
        }
        "chunkMarkdown" | "chunkXml" | "chunkExample" => {
            let content = str_of(input, "content").unwrap();
            let path = str_of(input, "path").unwrap();
            let package = package(input.get("pkg").unwrap());
            let max = num_of(input, "max");
            let chunks = match op {
                "chunkMarkdown" => {
                    let source = DocSourceType::from(str_of(input, "source").unwrap().as_str());
                    chunk_markdown(&content, &path, &package, source, max)
                }
                "chunkXml" => chunk_xml_docs(&content, &path, &package),
                _ => chunk_csharp_example(&content, &path, &package, max),
            };
            Some(match chunks {
                Ok(chunks) => Outcome::Ok(stamped(chunks.into_iter().map(|c| c.widen()))),
                Err(e) => error(&format!("{:?}", e.kind), &e.message),
            })
        }
        "rerankFramework" => {
            let hits: Vec<VectorSearchHit> = list(input.get("hits"))
                .iter()
                .map(|h| VectorSearchHit {
                    id: str_of(h, "id").unwrap(),
                    chunk: chunk_from_value(h.get("chunk").unwrap()),
                    score: num_of(h, "score").unwrap(),
                    distance_metric: None,
                })
                .collect();
            let query = str_of(input, "query").unwrap();
            let results = rerank_with_framework_priority(&query, &hits, None);
            ok(arr(results.iter().map(|r| {
                object([
                    ("id", text(&r.chunk.base.id)),
                    ("vectorScore", num(r.vector_score)),
                    ("finalScore", num(r.final_score)),
                    (
                        "matched",
                        arr(r
                            .matched_keywords
                            .iter()
                            .flatten()
                            .map(|k| Value::String(k.clone()))),
                    ),
                ])
            })))
        }
        "formatCode" | "formatComposite" => {
            let results: Vec<SearchResult> =
                list(input.get("results")).iter().map(result_of).collect();
            let budget = budget_of(input.get("budget"));
            let code = code_pipeline(input);
            let out = if op == "formatCode" {
                sb_contracts::rag::traits::IRAGPipeline::format_context_with_spans(
                    &code,
                    &results,
                    budget.as_ref(),
                )
            } else {
                let docs = sb_retrieval::rag::docs::doc_rag_pipeline::DocRAGPipeline::new(
                    Rc::new(world::Nothing),
                    Rc::new(world::Nothing),
                );
                let composite =
                    CompositeRAGPipeline::new(code, docs, Rc::new(world::Nothing), Vec::new());
                sb_contracts::rag::traits::IRAGPipeline::format_context_with_spans(
                    &composite,
                    &results,
                    budget.as_ref(),
                )
            };
            Some(match out.expect("both pipelines format with spans") {
                Ok(out) => Outcome::Ok(formatted(out)),
                Err(e) => app_error(&e),
            })
        }
        _ => None,
    }
}
