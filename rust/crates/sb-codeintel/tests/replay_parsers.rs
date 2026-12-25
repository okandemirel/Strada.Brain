//! The parsers, the source readers, the analyzer and the extractors against cases recorded from
//! the original (`fixtures/sb-codeintel/W3-CI1/record-parsers.ts`).

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::*;
use sb_codeintel::agents::autonomy::csharp_source::*;
use sb_codeintel::intelligence::code_quality::*;
use sb_codeintel::intelligence::csharp_deep_parser::*;
use sb_codeintel::intelligence::csharp_parser::parse_csharp_file;
use sb_codeintel::intelligence::csharp_tokenizer::tokenize;
use sb_codeintel::vault::symbol_extractor::index::get_extractor_for;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput,
};
use sb_contracts::vault::vault_interface::VaultFileLang;
use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_replay::{Case, Outcome, object, to_number};

fn units(v: &Value) -> Vec<u16> {
    v.as_str().unwrap().units().to_vec()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}

/// `[before, open, n, after, close]`.
fn deep(v: &Value) -> Vec<u16> {
    let parts = list(v);
    let times = to_number(&parts[2]) as usize;
    let mut out = units(&parts[0]);
    out.extend(units(&parts[1]).repeat(times));
    out.extend(units(&parts[3]));
    out.extend(units(&parts[4]).repeat(times));
    out
}

fn extract(
    lang: &str,
    path: &str,
    content: Vec<u16>,
) -> Result<ExtractOutput, sb_contracts::AppError> {
    let (file_lang, extract_lang) = match lang {
        "csharp" => (VaultFileLang::Csharp, ExtractLang::Csharp),
        "typescript" => (VaultFileLang::Typescript, ExtractLang::Typescript),
        _ => (VaultFileLang::Markdown, ExtractLang::Markdown),
    };
    let input = ExtractInput {
        path: path.to_owned(),
        content: JsString::from_units(content),
        lang: extract_lang,
    };
    let extractor = get_extractor_for(&file_lang).unwrap();
    sb_rt::run(async move { extractor.extract(input).await }).unwrap()
}

fn quality(error: QualityError) -> Outcome {
    match error {
        QualityError::Js(e) => e.into(),
        other => Outcome::error("FileNotAnalyzedError", other.to_string()),
    }
}

fn or_thrown<T>(result: Result<T, JsError>, write: impl FnOnce(T) -> Value) -> Outcome {
    result.map_or_else(Outcome::from, |v| Outcome::Ok(write(v)))
}

fn report_of(spec: &Value) -> ProjectQualityReport {
    let summary = spec.get("summary").unwrap();
    let count = |v: &Value, key: &str| to_number(v.get(key).unwrap()) as usize;
    let of = |v: &Value, key: &str| text(v.get(key).unwrap());
    let severity = |s: &str| match s {
        "error" => IssueSeverity::Error,
        "warning" => IssueSeverity::Warning,
        _ => IssueSeverity::Info,
    };
    let score = spec.get("overallScore").unwrap();
    ProjectQualityReport {
        overall_score: score.as_number(),
        file_reports: Vec::new(),
        summary: QualitySummary {
            total_files: count(summary, "totalFiles"),
            error_count: count(summary, "errorCount"),
            warning_count: count(summary, "warningCount"),
            info_count: count(summary, "infoCount"),
            category_breakdown: match summary.get("categoryBreakdown").unwrap() {
                Value::Object(o) => o
                    .iter()
                    .map(|(k, v)| {
                        let category = match k.to_string_lossy().as_str() {
                            "naming" => IssueCategory::Naming,
                            "complexity" => IssueCategory::Complexity,
                            _ => IssueCategory::Architecture,
                        };
                        (category, to_number(v) as usize)
                    })
                    .collect(),
                _ => Vec::new(),
            },
            worst_files: list(summary.get("worstFiles").unwrap())
                .iter()
                .map(|f| WorstFile {
                    file_path: of(f, "filePath"),
                    score: count(f, "score") as i64,
                })
                .collect(),
            skipped_files: list(summary.get("skippedFiles").unwrap())
                .iter()
                .map(|f| SkippedFile {
                    file_path: of(f, "filePath"),
                    reason: of(f, "reason"),
                })
                .collect(),
            ..QualitySummary::default()
        },
        top_issues: list(spec.get("topIssues").unwrap())
            .iter()
            .map(|i| QualityIssue {
                severity: severity(&of(i, "severity")),
                category: IssueCategory::Naming,
                rule: "r",
                message: JsString::from(of(i, "message")),
                file_path: of(i, "filePath"),
                line: count(i, "line"),
                suggestion: i.get("suggestion").map(|s| JsString::from(text(s))),
            })
            .collect(),
    }
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "tokenize" => Outcome::Ok(tokens(&tokenize(&units(input)))),
        "parseDeep" => or_thrown(parse_deep(&units(input), "a/B.cs"), |a| ast(&a)),
        "parseCSharpFile" => {
            or_thrown(parse_csharp_file(&units(input), "a/B.cs"), |i| file_info(&i))
        }
        "strip" => or_thrown(
            strip_cs_comments(&units(&list(input)[0]), list(input)[1] == Value::Bool(true)),
            |t| j(&t),
        ),
        "declaresCsTest" => or_thrown(declares_cs_test(&units(input)), b),
        "analyzeFile" => analyze_file(input.as_str().unwrap(), "a/B.cs")
            .map_or_else(quality, |r| Outcome::Ok(file_report(&r))),
        "query" => or_thrown(parse_deep(&units(input), "q"), |a| {
            array(flatten_types(&a), |t| {
                let found = match t {
                    TypeDecl::Class(c) => {
                        Some((get_dependencies(c), get_injected_dependencies(c)))
                    }
                    TypeDecl::Struct(c) => {
                        Some((get_dependencies(c), get_injected_dependencies(c)))
                    }
                    _ => None,
                };
                Value::Array(vec![
                    j(t.name()),
                    found.map_or(Value::Null, |(d, i)| Value::Array(vec![texts(&d), texts(&i)])),
                ])
            })
        }),
        "extract" => {
            let lang = text(&list(input)[0]);
            let out = extract(&lang, &text(&list(input)[1]), units(&list(input)[2]));
            out.map_or_else(
                |e| Outcome::error(e.name, e.message),
                |o| Outcome::Ok(extracted(&o, lang == "markdown")),
            )
        }
        "isVendorPath" => Outcome::Ok(b(is_vendor_path(&text(input)))),
        "stripGenericArgs" => {
            Outcome::Ok(j(&strip_generic_args(input.as_str().unwrap())))
        }
        "size" => {
            let content = deep(input);
            let ast = parse_deep(&content, "big.cs").unwrap();
            let info = parse_csharp_file(&content, "big.cs");
            or_thrown(info, |i| {
                let found = ast.not_parsed.map_or(Value::Null, |p| {
                    object([
                        ("reason", s("file-too-large")),
                        ("contentLength", n(p.content_length)),
                        ("limit", n(p.limit)),
                    ])
                });
                Value::Array(vec![found, n(i.classes.len())])
            })
        }
        "analyzeBig" => analyze_file(&JsString::from_units(deep(input)), "big.cs")
            .map_or_else(quality, |r| Outcome::Ok(Value::from(r.score as f64))),
        "depth" => or_thrown(parse_deep(&deep(input), "d.cs"), |a| {
            n(flatten_types(&a).len())
        }),
        "depthAnalyze" => analyze_file(&JsString::from_units(deep(input)), "d.cs").map_or_else(
            quality,
            |r| {
                Outcome::Ok(Value::Array(vec![
                    Value::from(r.score as f64),
                    n(r.issues.len()),
                    n(r.metrics.class_count),
                ]))
            },
        ),
        "depthStrip" => or_thrown(strip_cs_comments(&deep(input), false), |t| n(t.len())),
        "depthTest" => or_thrown(declares_cs_test(&deep(input)), b),
        "depthExtract" => {
            let lang = text(&list(input)[0]);
            let path = if lang == "csharp" { "d.cs" } else { "d.ts" };
            extract(&lang, path, deep(&list(input)[1])).map_or_else(
                |e| Outcome::error(e.name, e.message),
                |o| {
                    Outcome::Ok(n(if lang == "csharp" {
                        o.symbols.len()
                    } else {
                        o.edges.len()
                    }))
                },
            )
        }
        "format" => Outcome::Ok(j(&format_quality_report(&report_of(input)))),
        other => panic!("no such op: {other}"),
    }
}

#[test]
fn replay() {
    let mine = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-codeintel/W3-CI1/parsers.json");
    let file = std::env::var_os("SB_CODEINTEL_PARSERS").map_or(mine, PathBuf::from);
    let cases = sb_replay::load(&file).unwrap();
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{report}");
}
