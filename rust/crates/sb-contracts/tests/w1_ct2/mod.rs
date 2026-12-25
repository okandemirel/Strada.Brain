//! Runs one recorded case on the port, and writes what came back as the original's objects.

use std::path::Path;

use sb_contracts::learning::chains::chain_types::*;
use sb_contracts::learning::error_signature::*;
use sb_contracts::learning::types::*;
use sb_contracts::memory::entry::MemoryImportance;
use sb_contracts::memory::manager::get_importance_value;
use sb_contracts::memory::unified::unified_memory_interface::*;
use sb_contracts::rag::docs::doc_rag_interface::*;
use sb_contracts::rag::types::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::zod::Schema;
use sb_replay::{Case, Outcome, assert_replay, number};

pub fn fixture(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-contracts/W1-CT2")
        .join(name);
    assert_replay(&path, run);
}

/// The values the recorder's markers stand for.
fn decode(value: &Value) -> Value {
    match value {
        Value::Object(o) => match o.get("$js").and_then(Value::as_str) {
            Some(marker) => match marker.to_string_lossy().as_str() {
                "undefined" => Value::Undefined,
                _ => Value::Number(sb_replay::to_number(value)),
            },
            None => Value::Object(o.iter().map(|(k, v)| (k.clone(), decode(v))).collect()),
        },
        Value::Array(items) => Value::Array(items.iter().map(decode).collect()),
        other => other.clone(),
    }
}

/// The other way: what JSON would lose, as the recorder writes it.
fn encode(value: &Value) -> Value {
    match value {
        Value::Undefined => undefined(),
        Value::Number(n) => number(*n),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), encode(v))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(encode).collect()),
        other => other.clone(),
    }
}

fn obj(value: &Value) -> &Object {
    value.as_object().unwrap()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn js(value: &Value) -> JsString {
    value.as_str().unwrap().clone()
}

fn text(value: &Value) -> String {
    js(value).to_string_lossy()
}

fn num(value: &Value) -> f64 {
    value.as_number().unwrap()
}

/// A member that is there and is neither `null` nor `undefined`.
fn member<'a>(o: &'a Object, key: &str) -> Option<&'a Value> {
    o.get(key)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null))
}

fn req<'a>(o: &'a Object, key: &str) -> &'a Value {
    o.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn string(s: impl Into<JsString>) -> Value {
    Value::String(s.into())
}

fn record<'a>(members: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (JsString::from(k), v))
            .collect(),
    )
}

/// An object with the members that are there.
fn present<'a>(members: impl IntoIterator<Item = (&'a str, Option<Value>)>) -> Value {
    record(members.into_iter().filter_map(|(k, v)| Some((k, v?))))
}

fn undefined() -> Value {
    record([("$js", string("undefined"))])
}

fn array<T>(values: impl IntoIterator<Item = T>, each: impl FnMut(T) -> Value) -> Value {
    Value::Array(values.into_iter().map(each).collect())
}

fn strings(values: &[JsString]) -> Value {
    array(values, |s| Value::String(s.clone()))
}

fn texts(values: &[Value]) -> Vec<JsString> {
    values.iter().map(js).collect()
}

fn signature_value(s: &ErrorSignature) -> Value {
    present([
        ("category", Some(string(s.category.as_str()))),
        ("code", s.code.as_deref().map(string)),
        ("file", s.file.as_deref().map(string)),
        ("line", s.line.map(number)),
    ])
}

fn details_value(d: ErrorDetails) -> Value {
    // The typed fields say what the kept object says.
    let typed = present([
        ("category", Some(string(d.category.as_str()))),
        ("code", d.code.as_deref().map(string)),
        ("file", d.file.as_deref().map(string)),
        ("line", d.line.map(number)),
        ("message", Some(Value::String(d.message))),
    ]);
    let kept = Value::Object(d.read_from);
    assert_eq!(typed, kept);
    kept
}

// ── Chains ─────────────────────────────────────────────────────────────────

fn mapping_value(m: &ChainStepMapping) -> Value {
    present([
        ("stepIndex", Some(number(m.step_index))),
        (
            "parameterName",
            Some(Value::String(m.parameter_name.clone())),
        ),
        ("source", Some(string(m.source.as_str()))),
        ("sourceKey", m.source_key.clone().map(Value::String)),
        ("defaultValue", m.default_value.clone()),
    ])
}

fn action_value(a: &CompensatingAction) -> Value {
    record([
        ("toolName", Value::String(a.tool_name.clone())),
        ("inputMappings", Value::Object(a.input_mappings.clone())),
    ])
}

fn node_value(n: &ChainStepNode) -> Value {
    present([
        ("stepId", Some(Value::String(n.step_id.clone()))),
        ("toolName", Some(Value::String(n.tool_name.clone()))),
        ("dependsOn", Some(strings(&n.depends_on))),
        ("reversible", Some(Value::Bool(n.reversible))),
        (
            "compensatingAction",
            n.compensating_action.as_ref().map(action_value),
        ),
    ])
}

fn metadata_value(m: &ChainMetadata) -> Value {
    present([
        ("toolSequence", Some(strings(&m.tool_sequence))),
        (
            "parameterMappings",
            Some(array(&m.parameter_mappings, mapping_value)),
        ),
        ("successRate", Some(number(m.success_rate))),
        ("occurrences", Some(number(m.occurrences))),
        (
            "sourceTrajectoryIds",
            m.source_trajectory_ids.as_deref().map(strings),
        ),
        ("description", m.description.clone().map(Value::String)),
    ])
}

fn metadata_v2_value(m: &ChainMetadataV2) -> Value {
    present([
        ("version", Some(number(2.0))),
        ("toolSequence", Some(strings(&m.tool_sequence))),
        ("steps", Some(array(&m.steps, node_value))),
        (
            "parameterMappings",
            Some(array(&m.parameter_mappings, mapping_value)),
        ),
        (
            "isFullyReversible",
            Some(Value::Bool(m.is_fully_reversible)),
        ),
        ("successRate", Some(number(m.success_rate))),
        ("occurrences", Some(number(m.occurrences))),
        (
            "sourceTrajectoryIds",
            m.source_trajectory_ids.as_deref().map(strings),
        ),
        ("description", m.description.clone().map(Value::String)),
    ])
}

fn output_value(o: &LLMChainOutput) -> Vec<(&'static str, Option<Value>)> {
    vec![
        ("name", Some(Value::String(o.name.clone()))),
        ("description", Some(Value::String(o.description.clone()))),
        (
            "parameterMappings",
            Some(array(&o.parameter_mappings, mapping_value)),
        ),
        ("inputSchema", o.input_schema.clone().map(Value::Object)),
    ]
}

fn schema(kind: &str) -> Schema {
    match kind {
        "mapping" => chain_step_mapping_schema(),
        "metadata" => chain_metadata_schema(),
        "output" => llm_chain_output_schema(),
        "action" => compensating_action_schema(),
        "node" => chain_step_node_schema(),
        "metadataV2" => chain_metadata_v2_schema(),
        "outputV2" => llm_chain_output_v2_schema(),
        other => panic!("no schema {other}"),
    }
}

/// The parsed value read into its type and written out again, which must lose nothing.
fn typed(kind: &str, data: Value) -> Value {
    let again = match kind {
        "mapping" => ChainStepMapping::from_parsed(&data).map(|m| mapping_value(&m)),
        "metadata" => ChainMetadata::from_parsed(&data).map(|m| metadata_value(&m)),
        "output" => LLMChainOutput::from_parsed(&data).map(|o| present(output_value(&o))),
        "action" => CompensatingAction::from_parsed(&data).map(|a| action_value(&a)),
        "node" => ChainStepNode::from_parsed(&data).map(|n| node_value(&n)),
        "metadataV2" => ChainMetadataV2::from_parsed(&data).map(|m| metadata_v2_value(&m)),
        "outputV2" => LLMChainOutputV2::from_parsed(&data).map(|o| {
            let mut members = output_value(&o.output);
            members.push(("steps", Some(array(&o.steps, node_value))));
            members.push((
                "isFullyReversible",
                Some(Value::Bool(o.is_fully_reversible)),
            ));
            present(members)
        }),
        other => panic!("no type {other}"),
    };
    assert_eq!(
        again.map(|a| encode(&a)),
        Some(encode(&data)),
        "typed {kind}"
    );
    data
}

fn component(value: &Value) -> Option<ComponentMetadata> {
    let o = value.as_object()?;
    let flag = |k: &str| member(o, k).map(|v| v.as_bool().unwrap());
    Some(ComponentMetadata {
        dangerous: flag("dangerous"),
        requires_confirmation: flag("requiresConfirmation"),
        control_plane_only: flag("controlPlaneOnly"),
        requires_bridge: flag("requiresBridge"),
    })
}

fn tool_step(value: &Value) -> ChainStepNode {
    let o = obj(value);
    ChainStepNode {
        step_id: "s".into(),
        tool_name: js(req(o, "toolName")),
        depends_on: Vec::new(),
        reversible: false,
        compensating_action: member(o, "compensatingAction").map(|c| CompensatingAction {
            tool_name: js(req(obj(c), "toolName")),
            input_mappings: Object::new(),
        }),
    }
}

// ── RAG ────────────────────────────────────────────────────────────────────

fn base_chunk(file_path: &str, hash: Option<String>) -> BaseChunk {
    BaseChunk {
        id: "c".to_owned(),
        content: JsString::default(),
        content_hash: String::new(),
        file_content_hash: hash,
        file_path: file_path.to_owned(),
        indexed_at: 0.0,
        embedding: None,
        read_from: Object::new(),
    }
}

fn chunk_of(kind: &str) -> Chunk {
    let kind = ChunkKind::from(kind);
    let body = match kind {
        ChunkKind::Generic => ChunkBody::Generic(GenericFields {
            metadata: Object::new(),
        }),
        ChunkKind::Doc(_) => ChunkBody::Doc(DocFields {
            kind,
            title: None,
            section: None,
            hierarchy: None,
        }),
        _ => ChunkBody::Code(CodeFields {
            kind,
            start_line: 1.0,
            end_line: 1.0,
            symbol: None,
            parent_symbol: None,
            namespace: None,
            language: "csharp".to_owned(),
            access_modifier: None,
            type_parameters: None,
        }),
    };
    Chunk {
        base: base_chunk("a.cs", None),
        body,
    }
}

// ── Constants ──────────────────────────────────────────────────────────────

fn constants() -> Value {
    let learning = &*DEFAULT_LEARNING_CONFIG;
    let memory = default_memory_config();
    let resilience = DEFAULT_RESILIENCE_CONFIG;
    record([
        (
            "categories",
            array(ERROR_SIGNATURE_CATEGORIES, |c| string(c.as_str())),
        ),
        ("maxFile", number(MAX_SIGNATURE_FILE_CHARS as f64)),
        ("msPerDay", number(MS_PER_DAY)),
        (
            "thresholds",
            record(CONFIDENCE_THRESHOLDS::ENTRIES.map(|(k, v)| (k, number(v)))),
        ),
        (
            "learningConfig",
            record([
                ("dbPath", string(learning.db_path.as_str())),
                ("batchSize", number(learning.batch_size)),
                (
                    "detectionIntervalMs",
                    number(learning.detection_interval_ms),
                ),
                (
                    "evolutionIntervalMs",
                    number(learning.evolution_interval_ms),
                ),
                (
                    "minConfidenceForCreation",
                    number(learning.min_confidence_for_creation),
                ),
                ("maxInstincts", number(learning.max_instincts)),
                ("enabled", Value::Bool(learning.enabled)),
                ("strategy", string(learning.strategy.as_str())),
                (
                    "minObservationsBeforeLearning",
                    number(learning.min_observations_before_learning),
                ),
                (
                    "autoArchiveThreshold",
                    number(learning.auto_archive_threshold),
                ),
                (
                    "trajectoryLevelCredit",
                    Value::Bool(learning.trajectory_level_credit),
                ),
                (
                    "observationRetentionDays",
                    number(learning.observation_retention_days),
                ),
                (
                    "exposureRetentionDays",
                    number(learning.exposure_retention_days),
                ),
                (
                    "historyRetentionDays",
                    number(learning.history_retention_days),
                ),
            ]),
        ),
        (
            "resilience",
            record([
                ("rollbackEnabled", Value::Bool(resilience.rollback_enabled)),
                ("parallelEnabled", Value::Bool(resilience.parallel_enabled)),
                (
                    "maxParallelBranches",
                    number(resilience.max_parallel_branches),
                ),
                (
                    "compensationTimeoutMs",
                    number(resilience.compensation_timeout_ms),
                ),
            ]),
        ),
        ("tiers", array(MemoryTier::MEMBERS, |t| string(*t))),
        (
            "provenance",
            array(
                [
                    HISTOGRAM_PROVENANCE,
                    TFIDF_PROVENANCE,
                    DEFAULT_PROVIDER_PROVENANCE,
                    UNKNOWN_PROVENANCE,
                ],
                string,
            ),
        ),
        (
            "memoryConfig",
            record([
                ("dbPath", string(memory.db_path.as_str())),
                ("dimensions", number(memory.dimensions)),
                (
                    "maxEntriesPerTier",
                    record([
                        ("working", number(memory.max_entries_per_tier.working)),
                        ("ephemeral", number(memory.max_entries_per_tier.ephemeral)),
                        ("persistent", number(memory.max_entries_per_tier.persistent)),
                    ]),
                ),
                (
                    "hnswParams",
                    record([
                        ("efConstruction", number(memory.hnsw_params.ef_construction)),
                        ("M", number(memory.hnsw_params.m)),
                        ("efSearch", number(memory.hnsw_params.ef_search)),
                    ]),
                ),
                (
                    "quantizationType",
                    string(memory.quantization_type.as_str()),
                ),
                ("cacheSize", number(memory.cache_size)),
                ("enableAutoTiering", Value::Bool(memory.enable_auto_tiering)),
                ("ephemeralTtlMs", number(memory.ephemeral_ttl_ms)),
                (
                    "autoCompactThreshold",
                    number(memory.auto_compact_threshold.unwrap()),
                ),
            ]),
        ),
        ("indexable", array(RAG_INDEXABLE_EXTENSIONS, string)),
        (
            "docPriority",
            array(DOC_SOURCE_PRIORITY, |(source, score)| {
                Value::Array(vec![string(source.as_str()), number(score)])
            }),
        ),
    ])
}

fn run(case: &Case) -> Outcome {
    let inp = &decode(&case.input);
    let pinned = |id: String| {
        let at = id.find('_').unwrap() + 1;
        let (prefix, uuid) = id.split_at(at);
        let shape: String = uuid
            .chars()
            .map(|c| {
                if matches!(c, '0'..='9' | 'a'..='f') {
                    'h'
                } else {
                    c
                }
            })
            .collect();
        assert_eq!(shape, "hhhhhhhh-hhhh-hhhh-hhhh-hhhhhhhhhhhh", "{id}");
        assert_eq!(uuid.as_bytes()[14], b'4');
        assert!(matches!(uuid.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        string(format!("{prefix}<uuid>"))
    };
    let root = || member(obj(inp), "root").map(text);
    let ok = match case.op.as_str() {
        "constants" => constants(),
        "getImportanceValue" => get_importance_value(&MemoryImportance::from(text(inp).as_str()))
            .map_or_else(undefined, number),
        "createInstinctId" => pinned(create_instinct_id().unwrap()),
        "createRuntimeArtifactId" => pinned(create_runtime_artifact_id().unwrap()),
        "signatureFile" => {
            signature_file(req(obj(inp), "value"), root().as_deref()).map_or_else(undefined, string)
        }
        "toErrorSignature" => {
            let input = req(obj(inp), "input");
            to_error_signature(input, root().as_deref())
                .map_or_else(undefined, |s| signature_value(&s))
        }
        "toSignatureErrorDetails" => {
            let input = req(obj(inp), "input");
            to_signature_error_details(input, root().as_deref())
                .map_or_else(undefined, details_value)
        }
        "errorSignatureMessage" => {
            let o = obj(inp);
            string(error_signature_message(&ErrorSignature {
                category: ErrorCategory::from(text(req(o, "category")).as_str()),
                code: member(o, "code").map(text),
                file: None,
                line: None,
            }))
        }
        "safeParse" => {
            let o = obj(inp);
            let kind = text(req(o, "schema"));
            match schema(&kind).safe_parse(req(o, "value").clone()) {
                Ok(data) => record([("data", encode(&typed(&kind, data)))]),
                Err(error) => record([
                    (
                        "issues",
                        array(error.issues(), |i| encode(&Value::Object(i.clone()))),
                    ),
                    ("message", string(error.message())),
                ]),
            }
        }
        "parseLLMJsonOutput" => {
            let o = obj(inp);
            let kind = text(req(o, "schema"));
            parse_llm_json_output(&js(req(o, "text")), &schema(&kind))
                .map_or(Value::Null, |data| encode(&typed(&kind, data)))
        }
        "stepsMatchSequence" => {
            let o = obj(inp);
            Value::Bool(steps_match_sequence(
                &texts(items(req(o, "steps"))),
                &texts(items(req(o, "sequence"))),
            ))
        }
        "isContiguousSubsequence" => {
            let o = obj(inp);
            Value::Bool(is_contiguous_subsequence(
                &texts(items(req(o, "shorter"))),
                &texts(items(req(o, "longer"))),
            ))
        }
        "chainToolNames" => {
            let o = obj(inp);
            let steps: Option<Vec<ChainStepNode>> =
                member(o, "steps").map(|s| items(s).iter().map(tool_step).collect());
            strings(&chain_tool_names(
                &texts(items(req(o, "toolSequence"))),
                steps.as_deref(),
            ))
        }
        "computeCompositeMetadata" => {
            let parts: Vec<_> = items(inp).iter().map(component).collect();
            let m = compute_composite_metadata(&parts);
            record([
                ("category", string(m.category.as_str())),
                ("dangerous", Value::Bool(m.dangerous)),
                ("requiresConfirmation", Value::Bool(m.requires_confirmation)),
                ("readOnly", Value::Bool(m.read_only)),
                ("controlPlaneOnly", Value::Bool(m.control_plane_only)),
                ("requiresBridge", Value::Bool(m.requires_bridge)),
            ])
        }
        "computeSuccessRate" => {
            let o = obj(inp);
            number(compute_success_rate(
                num(req(o, "occurrences")),
                num(req(o, "successCount")),
            ))
        }
        "safeStringify" => {
            let o = obj(inp);
            let value = req(o, "value");
            let max = member(o, "max").map(|m| num(m) as i64);
            Value::String(safe_stringify(value, max))
        }
        "migrateV1toV2" => {
            let v2 = migrate_v1_to_v2(&ChainMetadata::from_parsed(inp).unwrap());
            let mut out = metadata_v2_value(&v2);
            // The original sets the member even when it is `undefined`, ahead of `description`.
            if let Value::Object(o) = &mut out
                && v2.source_trajectory_ids.is_none()
            {
                let description = o.remove("description");
                o.insert("sourceTrajectoryIds", undefined());
                if let Some(description) = description {
                    o.insert("description", description);
                }
            }
            encode(&out)
        }
        "isCodeChunk" => Value::Bool(is_code_chunk(&chunk_of(&text(inp)))),
        "isDocumentationChunk" => Value::Bool(is_documentation_chunk(&chunk_of(&text(inp)))),
        "isRagIndexableFile" => Value::Bool(is_rag_indexable_file(&text(inp))),
        "estimateTokens" => number(estimate_tokens(&js(inp))),
        "collectIndexedFiles" => {
            let chunks: Vec<BaseChunk> = items(inp)
                .iter()
                .map(|c| {
                    let o = obj(c);
                    base_chunk(
                        &text(req(o, "filePath")),
                        member(o, "fileContentHash").map(text),
                    )
                })
                .collect();
            array(collect_indexed_files(&chunks), |f| {
                present([
                    ("filePath", Some(string(f.file_path))),
                    ("fileContentHash", f.file_content_hash.map(string)),
                ])
            })
        }
        "isFrameworkDocChunk" => Value::Bool(is_framework_doc_chunk(inp)),
        other => panic!("unknown operation {other}"),
    };
    Outcome::ok(ok)
}
